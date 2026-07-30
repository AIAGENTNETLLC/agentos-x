//! Sound panel — PulseAudio pactl / WirePlumber wpctl (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};
// run_cmd_loose used by set_muted verify path

#[derive(Debug, Clone, PartialEq)]
pub struct SoundState {
    pub backend: String,
    pub sink_name: String,
    pub volume_pct: u32,
    pub muted: bool,
    pub summary: String,
}

/// Parse `pactl get-sink-volume @DEFAULT_SINK@` (shipped).
/// Example: `Volume: front-left: 30000 /  46% / -20.25 dB,   front-right: 30000 /  46% / -20.25 dB`
pub fn parse_pactl_volume(stdout: &str) -> Option<u32> {
    // take first NN%
    for token in stdout.split_whitespace() {
        if let Some(num) = token.strip_suffix('%') {
            if let Ok(v) = num.parse::<u32>() {
                return Some(v.min(150));
            }
        }
    }
    None
}

/// Parse `pactl get-sink-mute @DEFAULT_SINK@` → Mute: yes/no (shipped).
pub fn parse_pactl_mute(stdout: &str) -> Option<bool> {
    let t = stdout.to_ascii_lowercase();
    if t.contains("yes") {
        Some(true)
    } else if t.contains("no") {
        Some(false)
    } else {
        None
    }
}

/// Parse `pactl get-default-sink` (shipped).
pub fn parse_default_sink(stdout: &str) -> String {
    stdout.trim().to_string()
}

/// Parse `wpctl get-volume @DEFAULT_AUDIO_SINK@` e.g. `Volume: 0.46 [MUTED]` (shipped).
pub fn parse_wpctl_volume(stdout: &str) -> (Option<u32>, bool) {
    let muted = stdout.to_ascii_lowercase().contains("muted");
    for token in stdout.split_whitespace() {
        if let Ok(f) = token.parse::<f32>() {
            if (0.0..=2.0).contains(&f) {
                return (Some((f * 100.0).round() as u32), muted);
            }
        }
    }
    (None, muted)
}

pub fn sound_summary(sink: &str, pct: u32, muted: bool) -> String {
    if muted {
        format!("{sink} · 静音 · {pct}%")
    } else {
        format!("{sink} · {pct}%")
    }
}

pub fn probe_sound() -> Result<SoundState, HostError> {
    if which("pactl").is_some() {
        let sink = run_cmd("pactl", &["get-default-sink"])
            .map(|s| parse_default_sink(&s))
            .unwrap_or_else(|_| "@DEFAULT_SINK@".into());
        let vol_out = run_cmd("pactl", &["get-sink-volume", "@DEFAULT_SINK@"])?;
        let volume_pct = parse_pactl_volume(&vol_out).unwrap_or(0);
        let muted = run_cmd_loose("pactl", &["get-sink-mute", "@DEFAULT_SINK@"])
            .ok()
            .and_then(|(_, o, _)| parse_pactl_mute(&o))
            .unwrap_or(false);
        let summary = sound_summary(&sink, volume_pct, muted);
        return Ok(SoundState {
            backend: "PulseAudio/pactl".into(),
            sink_name: sink,
            volume_pct,
            muted,
            summary,
        });
    }
    if which("wpctl").is_some() {
        let out = run_cmd("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])?;
        let (pct, muted) = parse_wpctl_volume(&out);
        let volume_pct = pct.unwrap_or(0);
        let summary = sound_summary("@DEFAULT_AUDIO_SINK@", volume_pct, muted);
        return Ok(SoundState {
            backend: "PipeWire/wpctl".into(),
            sink_name: "@DEFAULT_AUDIO_SINK@".into(),
            volume_pct,
            muted,
            summary,
        });
    }
    Err(HostError::new(
        "声音后端不可用（无 pactl/wpctl）— 音频服务未运行或不在本机",
    ))
}

/// Pure: volume within tolerance of want.
pub fn volume_matches(want: u32, observed: u32, tol: u32) -> bool {
    let a = want as i32;
    let b = observed as i32;
    (a - b).unsigned_abs() <= tol
}

pub fn set_volume_pct(pct: u32) -> Result<(), HostError> {
    let pct = pct.min(150);
    if which("pactl").is_some() {
        let arg = format!("{pct}%");
        let _ = run_cmd("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &arg])?;
        let vol_out = run_cmd("pactl", &["get-sink-volume", "@DEFAULT_SINK@"])?;
        let got = parse_pactl_volume(&vol_out).unwrap_or(0);
        if !volume_matches(pct, got, 3) {
            return Err(HostError::new(format!(
                "音量未变为 {pct}%（读回 {got}%）"
            )));
        }
        return Ok(());
    }
    if which("wpctl").is_some() {
        let f = format!("{:.2}", (pct as f32) / 100.0);
        let _ = run_cmd("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &f])?;
        let out = run_cmd("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])?;
        let (got, _) = parse_wpctl_volume(&out);
        let got = got.unwrap_or(0);
        if !volume_matches(pct, got, 3) {
            return Err(HostError::new(format!(
                "音量未变为 {pct}%（读回 {got}%）"
            )));
        }
        return Ok(());
    }
    Err(HostError::new("无法设置音量：缺少 pactl/wpctl"))
}

pub fn set_muted(muted: bool) -> Result<(), HostError> {
    if which("pactl").is_some() {
        let arg = if muted { "1" } else { "0" };
        let _ = run_cmd("pactl", &["set-sink-mute", "@DEFAULT_SINK@", arg])?;
        let out = run_cmd_loose("pactl", &["get-sink-mute", "@DEFAULT_SINK@"])
            .map(|(_, o, _)| o)
            .unwrap_or_default();
        if parse_pactl_mute(&out) != Some(muted) {
            return Err(HostError::new("静音状态未按预期更新"));
        }
        return Ok(());
    }
    if which("wpctl").is_some() {
        let arg = if muted { "1" } else { "0" };
        let _ = run_cmd("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", arg])?;
        let out = run_cmd("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])?;
        let (_, m) = parse_wpctl_volume(&out);
        if m != muted {
            return Err(HostError::new("静音状态未按预期更新"));
        }
        return Ok(());
    }
    Err(HostError::new("无法设置静音：缺少 pactl/wpctl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pactl_volume_and_mute() {
        let v = "Volume: front-left: 30000 /  46% / -20.25 dB,   front-right: 30000 /  46% / -20.25 dB\n";
        assert_eq!(parse_pactl_volume(v), Some(46));
        assert_eq!(parse_pactl_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_pactl_mute("Mute: no\n"), Some(false));
        let (p, m) = parse_wpctl_volume("Volume: 0.46 [MUTED]\n");
        assert_eq!(p, Some(46));
        assert!(m);
        let (p2, m2) = parse_wpctl_volume("Volume: 0.80\n");
        assert_eq!(p2, Some(80));
        assert!(!m2);
    }

    #[test]
    fn volume_match_tolerance() {
        assert!(volume_matches(70, 70, 3));
        assert!(volume_matches(70, 72, 3));
        assert!(!volume_matches(70, 80, 3));
    }
}
