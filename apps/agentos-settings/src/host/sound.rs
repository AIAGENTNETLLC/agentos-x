//! Sound panel — PulseAudio pactl / WirePlumber wpctl (shipped).

use super::common::{run_cmd, run_cmd_loose, which, HostError};
// run_cmd_loose used by set_muted verify path

#[derive(Debug, Clone, PartialEq)]
pub struct SoundState {
    pub backend: String,
    pub sink_name: String,
    /// M2 P5: 可选输出设备列表（pactl list short sinks；wpctl 路径为空 → 静态行）。
    pub sinks: Vec<String>,
    pub volume_pct: u32,
    pub muted: bool,
    /// M2: 主音量 dB（pactl 音量行解析；wpctl 无 → None 不显示）。
    pub db: Option<f32>,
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

/// Parse `pactl get-sink-volume @DEFAULT_SINK@` → first dB value (pure).
/// Example: `Volume: front-left: 30000 /  46% / -20.25 dB, …` → Some(-20.25)
pub fn parse_pactl_db(stdout: &str) -> Option<f32> {
    let mut toks = stdout.split_whitespace().peekable();
    while let Some(tok) = toks.next() {
        if tok == "dB" || tok.ends_with("dB") {
            continue;
        }
        if let Ok(v) = tok.parse::<f32>() {
            // dB 值 ≤ 0（增益例外 0+），且下一个 token 是 "dB"
            if toks.peek().map(|t| t.starts_with("dB")).unwrap_or(false) {
                return Some(v);
            }
        }
    }
    None
}

/// Parse `pactl list short sinks` → raw sink names (pure).
/// Line: `0\talsa_output.pci-…analog-stereo\tmodule-alsa-card.c\ts16le 2ch 48000Hz\tSUSPENDED`
pub fn parse_pactl_sink_list(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|l| {
            let name = l.split('\t').nth(1)?.trim();
            if name.is_empty() {
                None
            } else {
                Some(name.to_string())
            }
        })
        .collect()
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
        if crate::i18n::ui_lang() == crate::i18n::UiLang::En {
            format!("{sink} · Muted · {pct}%")
        } else {
            format!("{sink} · 静音 · {pct}%")
        }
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
        let db = parse_pactl_db(&vol_out);
        let muted = run_cmd_loose("pactl", &["get-sink-mute", "@DEFAULT_SINK@"])
            .ok()
            .and_then(|(_, o, _)| parse_pactl_mute(&o))
            .unwrap_or(false);
        let sinks = run_cmd_loose("pactl", &["list", "short", "sinks"])
            .ok()
            .map(|(_, o, _)| parse_pactl_sink_list(&o))
            .unwrap_or_default();
        let summary = sound_summary(&sink, volume_pct, muted);
        return Ok(SoundState {
            backend: "PulseAudio/pactl".into(),
            sink_name: sink,
            sinks,
            volume_pct,
            muted,
            db,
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
            sinks: Vec::new(),
            volume_pct,
            muted,
            db: None,
            summary,
        });
    }
    Err(HostError::new(crate::i18n::tr(
        "声音后端不可用（无 pactl/wpctl）— 音频服务未运行或不在本机",
        "Sound backend unavailable (no pactl/wpctl) — audio service not running or not on this host",
    )))
}

/// Pure: volume within tolerance of want.
pub fn volume_matches(want: u32, observed: u32, tol: u32) -> bool {
    let a = want as i32;
    let b = observed as i32;
    (a - b).unsigned_abs() <= tol
}

/// M2 P3-a: raw sink token → i18n key (host stays lang-agnostic; UI translates).
/// `@DEFAULT_AUDIO_SINK@` 裸串从此不上桌。
pub fn sink_name_key(raw: &str) -> &'static str {
    let r = raw.trim();
    if r.is_empty() || r == "@DEFAULT_AUDIO_SINK@" || r == "@DEFAULT_SINK@" {
        return "sink_default";
    }
    let l = r.to_ascii_lowercase();
    if l.starts_with("bluez_output") || l.starts_with("bluez_sink") {
        return "sink_bluetooth";
    }
    if l.contains("usb") {
        return "sink_usb";
    }
    if l.starts_with("alsa_output") || l.starts_with("alsa.") {
        return "sink_builtin";
    }
    "sink_unknown"
}

/// M2 P5: 切换默认输出（写后读回验证，拒绝假成功）。
pub fn set_default_sink(name: &str) -> Result<(), HostError> {
    if name.trim().is_empty() {
        return Err(HostError::new(crate::i18n::tr(
            "输出设备名为空",
            "Output device name is empty",
        )));
    }
    if which("pactl").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "pactl 不可用，无法切换输出设备",
            "pactl unavailable — cannot switch output device",
        )));
    }
    let _ = run_cmd("pactl", &["set-default-sink", name])?;
    let cur = run_cmd("pactl", &["get-default-sink"])?;
    if parse_default_sink(&cur) != name {
        return Err(HostError::new(crate::i18n::tr(
            "默认输出未切换（读回不符，拒绝宣称成功）",
            "Default output did not change (read-back mismatch, refusing success)",
        )));
    }
    Ok(())
}

pub fn set_volume_pct(pct: u32) -> Result<(), HostError> {
    let pct = pct.min(150);
    if which("pactl").is_some() {
        let arg = format!("{pct}%");
        let _ = run_cmd("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &arg])?;
        let vol_out = run_cmd("pactl", &["get-sink-volume", "@DEFAULT_SINK@"])?;
        let got = parse_pactl_volume(&vol_out).unwrap_or(0);
        if !volume_matches(pct, got, 3) {
            return Err(HostError::new(crate::i18n::tr(
                &format!("音量未变为 {pct}%（读回 {got}%）"),
                &format!("Volume did not become {pct}% (read back {got}%)"),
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
            return Err(HostError::new(crate::i18n::tr(
                &format!("音量未变为 {pct}%（读回 {got}%）"),
                &format!("Volume did not become {pct}% (read back {got}%)"),
            )));
        }
        return Ok(());
    }
    Err(HostError::new(crate::i18n::tr(
        "无法设置音量：缺少 pactl/wpctl",
        "Cannot set volume: pactl/wpctl missing",
    )))
}

pub fn set_muted(muted: bool) -> Result<(), HostError> {
    if which("pactl").is_some() {
        let arg = if muted { "1" } else { "0" };
        let _ = run_cmd("pactl", &["set-sink-mute", "@DEFAULT_SINK@", arg])?;
        let out = run_cmd_loose("pactl", &["get-sink-mute", "@DEFAULT_SINK@"])
            .map(|(_, o, _)| o)
            .unwrap_or_default();
        if parse_pactl_mute(&out) != Some(muted) {
            return Err(HostError::new(crate::i18n::tr(
                "静音状态未按预期更新",
                "Mute state did not update as expected",
            )));
        }
        return Ok(());
    }
    if which("wpctl").is_some() {
        let arg = if muted { "1" } else { "0" };
        let _ = run_cmd("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", arg])?;
        let out = run_cmd("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])?;
        let (_, m) = parse_wpctl_volume(&out);
        if m != muted {
            return Err(HostError::new(crate::i18n::tr(
                "静音状态未按预期更新",
                "Mute state did not update as expected",
            )));
        }
        return Ok(());
    }
    Err(HostError::new(crate::i18n::tr(
        "无法设置静音：缺少 pactl/wpctl",
        "Cannot set mute: pactl/wpctl missing",
    )))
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

    #[test]
    fn sink_name_key_maps_raw_tokens() {
        assert_eq!(sink_name_key("@DEFAULT_AUDIO_SINK@"), "sink_default");
        assert_eq!(sink_name_key("@DEFAULT_SINK@"), "sink_default");
        assert_eq!(sink_name_key(""), "sink_default");
        assert_eq!(
            sink_name_key("bluez_output.AA_BB_CC_DD_EE_FF.1"),
            "sink_bluetooth"
        );
        assert_eq!(
            sink_name_key("alsa_output.usb-Generic_Audio-00.analog-stereo"),
            "sink_usb"
        );
        assert_eq!(
            sink_name_key("alsa_output.pci-0000_00_1f.3.analog-stereo"),
            "sink_builtin"
        );
        assert_eq!(sink_name_key("something_else"), "sink_unknown");
    }

    #[test]
    fn pactl_db_and_sink_list() {
        let v = "Volume: front-left: 30000 /  46% / -20.25 dB,   front-right: 30000 /  46% / -20.25 dB\n";
        assert_eq!(parse_pactl_db(v), Some(-20.25));
        assert_eq!(parse_pactl_db("Volume: 0.46\n"), None);
        let list = "0\talsa_output.pci-0000_00_1f.3.analog-stereo\tmodule-alsa-card.c\ts16le 2ch 48000Hz\tRUNNING\n\
                    54\tbluez_output.AA_BB_CC_DD_EE_FF.1\tmodule-bluez5-device.c\ts16le 2ch 48000Hz\tSUSPENDED\n";
        let sinks = parse_pactl_sink_list(list);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0], "alsa_output.pci-0000_00_1f.3.analog-stereo");
        assert_eq!(sinks[1], "bluez_output.AA_BB_CC_DD_EE_FF.1");
        assert!(parse_pactl_sink_list("").is_empty());
    }
}
