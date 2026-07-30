//! Display panel — xrandr / wlr-randr (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayOutput {
    pub name: String,
    pub connected: bool,
    pub primary: bool,
    pub current_mode: String,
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
                if t.contains('*') && o.current_mode.is_empty() {
                    o.current_mode = mode.to_string();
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
        "无已连接显示器".into()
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
    Err(HostError::new(
        "显示后端不可用（无 xrandr/wlr-randr）— 可能无图形会话",
    ))
}

/// Pure: after set, primary/named output current_mode should match want.
pub fn verify_output_mode(outputs: &[DisplayOutput], name: &str, want_mode: &str) -> Result<(), String> {
    let o = outputs
        .iter()
        .find(|o| o.name == name)
        .ok_or_else(|| format!("未找到输出 {name}"))?;
    if o.current_mode == want_mode {
        Ok(())
    } else {
        Err(format!(
            "{name} 模式未变为 {want_mode}（当前 {}）",
            o.current_mode
        ))
    }
}

/// Set mode on connected output (real control) with post-verify.
pub fn set_display_mode(output: &str, mode: &str) -> Result<(), HostError> {
    if which("xrandr").is_none() {
        return Err(HostError::new("xrandr 不可用，无法设置分辨率"));
    }
    if output.is_empty() || mode.is_empty() {
        return Err(HostError::new("输出或模式为空"));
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
        .ok_or_else(|| HostError::new("无已连接显示器"))?;
    if o.modes.is_empty() {
        return Err(HostError::new(format!("{} 无可切换模式列表", o.name)));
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
        assert!(outs[0].modes.contains(&"1680x1050".into()));
        assert!(!outs[1].connected);
        let s = display_summary(&outs);
        assert!(s.contains("eDP-1"));
        assert!(s.contains("1920x1080"));
        assert!(verify_output_mode(&outs, "eDP-1", "1920x1080").is_ok());
        assert!(verify_output_mode(&outs, "eDP-1", "1280x720").is_err());
    }
}
