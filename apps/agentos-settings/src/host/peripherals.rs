//! Keyboard + pointer (mouse/touchpad) — gsettings peripherals (shipped).
//! True linkage: set → get must match want (with numeric tolerance where needed).

use super::common::{run_cmd, which, HostError};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardState {
    pub backend: String,
    pub repeat_interval_ms: Option<u32>,
    pub delay_ms: Option<u32>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PointerState {
    pub backend: String,
    pub natural_scroll: Option<bool>,
    pub speed: Option<f32>,
    pub tap_to_click: Option<bool>,
    /// Which schema provided values (mouse / touchpad / both).
    pub source: String,
    pub summary: String,
}

/// Parse gsettings uint: `uint32 30` or bare `30`.
pub fn parse_gsettings_u32(stdout: &str) -> Option<u32> {
    stdout
        .split_whitespace()
        .rev()
        .find_map(|t| t.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok())
}

/// Parse gsettings boolean: `true` / `false`.
pub fn parse_gsettings_bool(stdout: &str) -> Option<bool> {
    let t = stdout.trim().to_ascii_lowercase();
    if t == "true" || t.ends_with("true") {
        Some(true)
    } else if t == "false" || t.ends_with("false") {
        Some(false)
    } else {
        None
    }
}

/// Parse gsettings double: `0.5` or `double 0.5`.
pub fn parse_gsettings_f32(stdout: &str) -> Option<f32> {
    stdout.split_whitespace().rev().find_map(|t| t.parse().ok())
}

pub fn keyboard_summary(interval: Option<u32>, delay: Option<u32>) -> String {
    if crate::i18n::ui_lang() == crate::i18n::UiLang::En {
        return match (interval, delay) {
            (Some(i), Some(d)) => format!("Repeat {i} ms · Delay {d} ms"),
            (Some(i), None) => format!("Repeat {i} ms"),
            (None, Some(d)) => format!("Delay {d} ms"),
            (None, None) => "Keyboard parameters unknown".into(),
        };
    }
    match (interval, delay) {
        (Some(i), Some(d)) => format!("重复间隔 {i} ms · 延迟 {d} ms"),
        (Some(i), None) => format!("重复间隔 {i} ms"),
        (None, Some(d)) => format!("延迟 {d} ms"),
        (None, None) => "键盘参数未知".into(),
    }
}

pub fn pointer_summary(natural: Option<bool>, speed: Option<f32>, tap: Option<bool>) -> String {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let mut parts = Vec::new();
    match natural {
        Some(true) => parts.push(if en { "Natural scrolling on".into() } else { "自然滚动 开".into() }),
        Some(false) => parts.push(if en { "Natural scrolling off".into() } else { "自然滚动 关".into() }),
        None => {}
    }
    if let Some(s) = speed {
        parts.push(if en { format!("Pointer speed {s:.2}") } else { format!("指针速度 {s:.2}") });
    }
    match tap {
        Some(true) => parts.push(if en { "Tap to click on".into() } else { "轻触点击 开".into() }),
        Some(false) => parts.push(if en { "Tap to click off".into() } else { "轻触点击 关".into() }),
        None => {}
    }
    if parts.is_empty() {
        if en { "Pointer parameters unknown".into() } else { "指针参数未知".into() }
    } else {
        parts.join(" · ")
    }
}

pub fn verify_u32(want: u32, observed: Option<u32>, tol: u32) -> Result<(), String> {
    match observed {
        Some(v) if v.abs_diff(want) <= tol => Ok(()),
        Some(v) => Err(crate::i18n::tr(
            &format!("值未变为 {want}（当前 {v}）"),
            &format!("Value did not become {want} (now {v})"),
        )),
        None => Err(crate::i18n::tr(
            "无法读回数值（拒绝宣称成功）",
            "Cannot read back value (refusing success)",
        )),
    }
}

pub fn verify_bool(want: bool, observed: Option<bool>) -> Result<(), String> {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    let on = if en { "on" } else { "开" };
    let off = if en { "off" } else { "关" };
    match observed {
        Some(v) if v == want => Ok(()),
        Some(v) => Err(if en {
            format!(
                "Toggle did not become {} (now {})",
                if want { on } else { off },
                if v { on } else { off }
            )
        } else {
            format!(
                "开关未变为 {}（当前 {}）",
                if want { on } else { off },
                if v { on } else { off }
            )
        }),
        None => Err(crate::i18n::tr(
            "无法读回开关（拒绝宣称成功）",
            "Cannot read back toggle (refusing success)",
        )),
    }
}

pub fn verify_f32(want: f32, observed: Option<f32>, tol: f32) -> Result<(), String> {
    match observed {
        Some(v) if (v - want).abs() <= tol => Ok(()),
        Some(v) => Err(crate::i18n::tr(
            &format!("速度未变为 {want:.2}（当前 {v:.2}）"),
            &format!("Speed did not become {want:.2} (now {v:.2})"),
        )),
        None => Err(crate::i18n::tr(
            "无法读回速度（拒绝宣称成功）",
            "Cannot read back speed (refusing success)",
        )),
    }
}

fn gget(schema: &str, key: &str) -> Option<String> {
    run_cmd("gsettings", &["get", schema, key]).ok()
}

pub fn probe_keyboard() -> Result<KeyboardState, HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "键盘后端不可用（无 gsettings）",
            "Keyboard backend unavailable (no gsettings)",
        )));
    }
    let schema = "org.gnome.desktop.peripherals.keyboard";
    let interval = gget(schema, "repeat-interval").and_then(|s| parse_gsettings_u32(&s));
    let delay = gget(schema, "delay").and_then(|s| parse_gsettings_u32(&s));
    if interval.is_none() && delay.is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "无法读取键盘重复参数（schema 可能未装）",
            "Cannot read keyboard repeat parameters (schema may be missing)",
        )));
    }
    Ok(KeyboardState {
        backend: schema.into(),
        repeat_interval_ms: interval,
        delay_ms: delay,
        summary: keyboard_summary(interval, delay),
    })
}

pub fn probe_pointer() -> Result<PointerState, HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "指针后端不可用（无 gsettings）",
            "Pointer backend unavailable (no gsettings)",
        )));
    }
    // Prefer touchpad when present (laptops); fall back to mouse.
    let tp = "org.gnome.desktop.peripherals.touchpad";
    let mouse = "org.gnome.desktop.peripherals.mouse";
    let mut natural = gget(tp, "natural-scroll").and_then(|s| parse_gsettings_bool(&s));
    let mut speed = gget(tp, "speed").and_then(|s| parse_gsettings_f32(&s));
    let tap = gget(tp, "tap-to-click").and_then(|s| parse_gsettings_bool(&s));
    let mut source = "touchpad".to_string();
    if natural.is_none() && speed.is_none() && tap.is_none() {
        natural = gget(mouse, "natural-scroll").and_then(|s| parse_gsettings_bool(&s));
        speed = gget(mouse, "speed").and_then(|s| parse_gsettings_f32(&s));
        source = "mouse".into();
    } else if natural.is_none() {
        // hybrid: fill natural from mouse if needed
        if let Some(n) = gget(mouse, "natural-scroll").and_then(|s| parse_gsettings_bool(&s)) {
            natural = Some(n);
            source = "touchpad+mouse".into();
        }
    }
    if natural.is_none() && speed.is_none() && tap.is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "无法读取鼠标/触控板参数（schema 可能未装）",
            "Cannot read mouse/touchpad parameters (schema may be missing)",
        )));
    }
    Ok(PointerState {
        backend: format!("gsettings/{source}"),
        natural_scroll: natural,
        speed,
        tap_to_click: tap,
        source,
        summary: pointer_summary(natural, speed, tap),
    })
}

pub fn set_keyboard_repeat_interval(ms: u32) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用",
            "gsettings unavailable",
        )));
    }
    let schema = "org.gnome.desktop.peripherals.keyboard";
    let arg = ms.to_string();
    let _ = run_cmd("gsettings", &["set", schema, "repeat-interval", &arg])?;
    for _ in 0..6 {
        let got = gget(schema, "repeat-interval").and_then(|s| parse_gsettings_u32(&s));
        if verify_u32(ms, got, 0).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    let got = gget(schema, "repeat-interval").and_then(|s| parse_gsettings_u32(&s));
    verify_u32(ms, got, 0).map_err(HostError::new)
}

pub fn set_keyboard_delay(ms: u32) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用",
            "gsettings unavailable",
        )));
    }
    let schema = "org.gnome.desktop.peripherals.keyboard";
    let arg = ms.to_string();
    let _ = run_cmd("gsettings", &["set", schema, "delay", &arg])?;
    for _ in 0..6 {
        let got = gget(schema, "delay").and_then(|s| parse_gsettings_u32(&s));
        if verify_u32(ms, got, 0).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    let got = gget(schema, "delay").and_then(|s| parse_gsettings_u32(&s));
    verify_u32(ms, got, 0).map_err(HostError::new)
}

fn pointer_schema_for_write() -> &'static str {
    // Prefer touchpad schema if it answers; else mouse.
    if gget("org.gnome.desktop.peripherals.touchpad", "natural-scroll").is_some()
        || gget("org.gnome.desktop.peripherals.touchpad", "speed").is_some()
    {
        "org.gnome.desktop.peripherals.touchpad"
    } else {
        "org.gnome.desktop.peripherals.mouse"
    }
}

pub fn set_natural_scroll(on: bool) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用",
            "gsettings unavailable",
        )));
    }
    let schema = pointer_schema_for_write();
    let arg = if on { "true" } else { "false" };
    let _ = run_cmd("gsettings", &["set", schema, "natural-scroll", arg])?;
    for _ in 0..6 {
        let got = gget(schema, "natural-scroll").and_then(|s| parse_gsettings_bool(&s));
        if verify_bool(on, got).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    let got = gget(schema, "natural-scroll").and_then(|s| parse_gsettings_bool(&s));
    verify_bool(on, got).map_err(HostError::new)
}

pub fn set_pointer_speed(speed: f32) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用",
            "gsettings unavailable",
        )));
    }
    let schema = pointer_schema_for_write();
    let clamped = speed.clamp(-1.0, 1.0);
    let arg = format!("{clamped:.2}");
    let _ = run_cmd("gsettings", &["set", schema, "speed", &arg])?;
    for _ in 0..6 {
        let got = gget(schema, "speed").and_then(|s| parse_gsettings_f32(&s));
        if verify_f32(clamped, got, 0.05).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    let got = gget(schema, "speed").and_then(|s| parse_gsettings_f32(&s));
    verify_f32(clamped, got, 0.05).map_err(HostError::new)
}

pub fn set_tap_to_click(on: bool) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用",
            "gsettings unavailable",
        )));
    }
    let schema = "org.gnome.desktop.peripherals.touchpad";
    let arg = if on { "true" } else { "false" };
    let _ = run_cmd("gsettings", &["set", schema, "tap-to-click", arg])?;
    for _ in 0..6 {
        let got = gget(schema, "tap-to-click").and_then(|s| parse_gsettings_bool(&s));
        if verify_bool(on, got).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    let got = gget(schema, "tap-to-click").and_then(|s| parse_gsettings_bool(&s));
    verify_bool(on, got).map_err(HostError::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_gsettings_scalars() {
        assert_eq!(parse_gsettings_u32("uint32 30\n"), Some(30));
        assert_eq!(parse_gsettings_u32("500"), Some(500));
        assert_eq!(parse_gsettings_bool("true"), Some(true));
        assert_eq!(parse_gsettings_bool("false\n"), Some(false));
        assert!((parse_gsettings_f32("0.35").unwrap() - 0.35).abs() < 0.001);
        assert!((parse_gsettings_f32("double -0.5").unwrap() + 0.5).abs() < 0.001);
    }

    #[test]
    fn verify_helpers_fail_closed() {
        assert!(verify_u32(30, Some(30), 0).is_ok());
        assert!(verify_u32(30, Some(31), 0).is_err());
        assert!(verify_bool(true, Some(false)).is_err());
        assert!(verify_bool(false, Some(false)).is_ok());
        assert!(verify_f32(0.5, Some(0.52), 0.05).is_ok());
        assert!(verify_f32(0.5, Some(0.9), 0.05).is_err());
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        assert!(keyboard_summary(Some(30), Some(500)).contains("重复间隔"));
        assert!(pointer_summary(Some(true), Some(0.2), Some(false)).contains("自然滚动 开"));
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let k_en = keyboard_summary(Some(30), Some(500));
        assert!(k_en.contains("Repeat") && k_en.contains("30"), "k_en={k_en}");
        assert!(
            k_en.chars().all(|c| !('\u{4e00}'..='\u{9fff}').contains(&c)),
            "keyboard_summary En has CJK: {k_en}"
        );
        let p_en = pointer_summary(Some(true), Some(0.2), Some(false));
        assert!(p_en.contains("Natural scrolling on"), "p_en={p_en}");
        assert!(
            p_en.chars().all(|c| !('\u{4e00}'..='\u{9fff}').contains(&c)),
            "pointer_summary En has CJK: {p_en}"
        );
        // Residual HostError paths must be English under En (skeptic).
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let missing = crate::i18n::tr("gsettings 不可用", "gsettings unavailable");
        assert_eq!(missing, "gsettings unavailable");
        assert!(!missing.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        let probe_err = crate::i18n::tr(
            "无法读取鼠标/触控板参数（schema 可能未装）",
            "Cannot read mouse/touchpad parameters (schema may be missing)",
        );
        assert!(probe_err.contains("Cannot read mouse"));
        assert!(!probe_err.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
    }
}
