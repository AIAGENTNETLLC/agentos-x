//! Display panel — xrandr / wlr-randr (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayOutput {
    pub name: String,
    pub connected: bool,
    pub primary: bool,
    pub current_mode: String,
    /// M2: 当前刷新率（`60.00*` 行内 `*` 档；无则空串不显示）。
    pub rate: String,
    pub modes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayState {
    pub backend: String,
    pub outputs: Vec<DisplayOutput>,
    pub summary: String,
}

/// Parse classic `xrandr` query text (shipped).
pub fn parse_xrandr_query(stdout: &str) -> Vec<DisplayOutput> {
    let mut outs = Vec::new();
    let mut cur: Option<DisplayOutput> = None;
    for line in stdout.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            // e.g. eDP-1 connected primary 1920x1080+0+0 ...
            // skip "Screen 0: ..." header lines
            if line.starts_with("Screen ") {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 {
                continue;
            }
            // require connected/disconnected token
            if parts[1] != "connected" && parts[1] != "disconnected" {
                continue;
            }
            if let Some(prev) = cur.take() {
                outs.push(prev);
            }
            let name = parts[0].to_string();
            let connected = parts[1] == "connected";
            let primary = parts.iter().any(|p| *p == "primary");
            let mut current_mode = String::new();
            for p in &parts[2..] {
                if p.contains('x') && p.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                {
                    // 1920x1080+0+0
                    current_mode = p.split('+').next().unwrap_or(p).to_string();
                    break;
                }
            }
            cur = Some(DisplayOutput {
                name,
                connected,
                primary,
                current_mode,
                rate: String::new(),
                modes: Vec::new(),
            });
        } else if let Some(ref mut o) = cur {
            // mode line: "   1920x1080     60.00*+  59.94"
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let mode = t.split_whitespace().next().unwrap_or("");
            if mode.contains('x')
                && mode
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
            {
                if !o.modes.iter().any(|m| m == mode) {
                    o.modes.push(mode.to_string());
                }
                if t.contains('*') {
                    if o.current_mode.is_empty() {
                        o.current_mode = mode.to_string();
                    }
                    // 当前档刷新率：带 `*` 的速率 token（剥 * + ）
                    if o.rate.is_empty() {
                        for tok in t.split_whitespace().skip(1) {
                            if tok.contains('*') {
                                o.rate = tok.trim_matches(['*', '+']).to_string();
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(prev) = cur.take() {
        outs.push(prev);
    }
    outs
}

pub fn display_summary(outputs: &[DisplayOutput]) -> String {
    let connected: Vec<_> = outputs.iter().filter(|o| o.connected).collect();
    if connected.is_empty() {
        if crate::i18n::ui_lang() == crate::i18n::UiLang::En {
            "No displays connected".into()
        } else {
            "无已连接显示器".into()
        }
    } else {
        connected
            .iter()
            .map(|o| {
                let mode = if o.current_mode.is_empty() {
                    "?"
                } else {
                    o.current_mode.as_str()
                };
                format!("{} {}", o.name, mode)
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// M2 P3-c: connector token → i18n key（eDP-1/HDMI-1 裸名不当主标题）。
pub fn output_name_key(name: &str) -> &'static str {
    let n = name.to_ascii_uppercase();
    if n.starts_with("EDP") || n.starts_with("LVDS") {
        "out_internal"
    } else if n.starts_with("HDMI")
        || n.starts_with("DP")
        || n.starts_with("DISPLAYPORT")
        || n.starts_with("VGA")
        || n.starts_with("DVI")
        || n.starts_with("USB-C")
    {
        "out_external"
    } else {
        "out_unknown"
    }
}

/// M2: 刷新率显示整形（`60.00`→`60`，`59.94`→`59.94`，空→空）。
pub fn fmt_rate_hz(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    let trimmed = t.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        t.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn probe_display() -> Result<DisplayState, HostError> {
    if which("xrandr").is_some() {
        let out = run_cmd("xrandr", &["--query"])?;
        let outputs = parse_xrandr_query(&out);
        if outputs.is_empty() {
            return Err(HostError::new("xrandr 未返回任何输出（无显示服务器？）"));
        }
        let summary = display_summary(&outputs);
        return Ok(DisplayState {
            backend: "xrandr".into(),
            outputs,
            summary,
        });
    }
    if which("wlr-randr").is_some() {
        let out = run_cmd_loose("wlr-randr", &[])
            .map(|(_, o, e)| if o.trim().is_empty() { e } else { o })?;
        // minimal: treat non-empty as backend present; parse roughly like xrandr names
        let mut outputs = Vec::new();
        for line in out.lines() {
            if line.starts_with(' ') || line.starts_with('\t') {
                continue;
            }
            let name = line.split_whitespace().next().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            outputs.push(DisplayOutput {
                name,
                connected: true,
                primary: false,
                current_mode: String::new(),
                rate: String::new(),
                modes: vec![],
            });
        }
        let summary = display_summary(&outputs);
        return Ok(DisplayState {
            backend: "wlr-randr".into(),
            outputs,
            summary,
        });
    }
    Err(HostError::new(crate::i18n::tr(
        "显示后端不可用（无 xrandr/wlr-randr）— 可能无图形会话",
        "Display backend unavailable (no xrandr/wlr-randr) — may be no graphical session",
    )))
}

/// Pure: after set, primary/named output current_mode should match want.
pub fn verify_output_mode(outputs: &[DisplayOutput], name: &str, want_mode: &str) -> Result<(), String> {
    let o = outputs
        .iter()
        .find(|o| o.name == name)
        .ok_or_else(|| {
            crate::i18n::tr(
                &format!("未找到输出 {name}"),
                &format!("Output not found: {name}"),
            )
        })?;
    if o.current_mode == want_mode {
        Ok(())
    } else {
        Err(crate::i18n::tr(
            &format!("{name} 模式未变为 {want_mode}（当前 {}）", o.current_mode),
            &format!(
                "{name} mode did not become {want_mode} (now {})",
                o.current_mode
            ),
        ))
    }
}

/// Set mode on connected output (real control) with post-verify.
pub fn set_display_mode(output: &str, mode: &str) -> Result<(), HostError> {
    if which("xrandr").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "xrandr 不可用，无法设置分辨率",
            "xrandr unavailable — cannot set resolution",
        )));
    }
    if output.is_empty() || mode.is_empty() {
        return Err(HostError::new(crate::i18n::tr(
            "输出或模式为空",
            "Output or mode is empty",
        )));
    }
    let _ = run_cmd("xrandr", &["--output", output, "--mode", mode])?;
    let out = run_cmd("xrandr", &["--query"])?;
    let outputs = parse_xrandr_query(&out);
    verify_output_mode(&outputs, output, mode).map_err(HostError::new)?;
    Ok(())
}

/// Cycle to next available mode on primary/first connected (control without UI picker).
pub fn cycle_next_mode(state: &DisplayState) -> Result<String, HostError> {
    let o = state
        .outputs
        .iter()
        .find(|o| o.connected && o.primary)
        .or_else(|| state.outputs.iter().find(|o| o.connected))
        .ok_or_else(|| {
            HostError::new(crate::i18n::tr(
                "无已连接显示器",
                "No displays connected",
            ))
        })?;
    if o.modes.is_empty() {
        return Err(HostError::new(crate::i18n::tr(
            &format!("{} 无可切换模式列表", o.name),
            &format!("{} has no switchable modes", o.name),
        )));
    }
    let idx = o
        .modes
        .iter()
        .position(|m| m == &o.current_mode)
        .unwrap_or(0);
    let next = &o.modes[(idx + 1) % o.modes.len()];
    set_display_mode(&o.name, next)?;
    Ok(format!("{} → {next}", o.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_xrandr_fixture() {
        let raw = "\
Screen 0: minimum 320 x 200, current 1920 x 1080, maximum 16384 x 16384
eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 309mm x 174mm
   1920x1080     60.00*+  59.97  
   1680x1050     59.95  
   1280x720      60.00  
HDMI-1 disconnected (normal left inverted right x axis y axis)
";
        let outs = parse_xrandr_query(raw);
        assert_eq!(outs.len(), 2);
        assert!(outs[0].connected);
        assert!(outs[0].primary);
        assert_eq!(outs[0].current_mode, "1920x1080");
        assert_eq!(outs[0].rate, "60.00");
        assert!(outs[0].modes.contains(&"1680x1050".into()));
        assert!(!outs[1].connected);
        let s = display_summary(&outs);
        assert!(s.contains("eDP-1"));
        assert!(s.contains("1920x1080"));
        assert!(verify_output_mode(&outs, "eDP-1", "1920x1080").is_ok());
        assert!(verify_output_mode(&outs, "eDP-1", "1280x720").is_err());
    }

    #[test]
    fn output_name_key_classifies_connectors() {
        assert_eq!(output_name_key("eDP-1"), "out_internal");
        assert_eq!(output_name_key("LVDS-1"), "out_internal");
        assert_eq!(output_name_key("HDMI-1"), "out_external");
        assert_eq!(output_name_key("HDMI-A-2"), "out_external");
        assert_eq!(output_name_key("DP-1"), "out_external");
        assert_eq!(output_name_key("VGA-1"), "out_external");
        assert_eq!(output_name_key("Virtual-1"), "out_unknown");
    }

    #[test]
    fn fmt_rate_hz_trims_zeros() {
        assert_eq!(fmt_rate_hz("60.00"), "60");
        assert_eq!(fmt_rate_hz("59.94"), "59.94");
        assert_eq!(fmt_rate_hz("144.00"), "144");
        assert_eq!(fmt_rate_hz(""), "");
    }
}
