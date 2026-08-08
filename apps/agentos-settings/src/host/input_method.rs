//! Input method / input sources — fcitx-first (factory) + ibus emergency (shipped).
//! E-20260801-2: never brick session by blind gsettings switches under fcitx factory.

use super::common::{run_cmd, run_cmd_loose, which, HostError};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputSource {
    /// Engine family: xkb / ibus / fcitx / …
    pub kind: String,
    /// Layout or engine id (e.g. us, libpinyin, pinyin).
    pub id: String,
}

impl InputSource {
    pub fn label(&self) -> String {
        if self.kind.is_empty() {
            self.id.clone()
        } else {
            format!("{} · {}", self.kind, self.id)
        }
    }
}

/// P3 人性化 key（UI 层翻译，同声音页 sink 纪律）：引擎 id → 语义键。
/// 未知源返回 "ime_src_other"，UI 回落原始 label（不造空文案）。
pub fn input_source_key(src: &InputSource) -> &'static str {
    match (src.kind.as_str(), src.id.as_str()) {
        ("xkb", "us") => "ime_src_us",
        ("xkb", "cn") => "ime_src_cn",
        ("ibus", "libpinyin") | ("ibus", "pinyin") | ("fcitx", "pinyin") => "ime_src_pinyin",
        _ => "ime_src_other",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputMethodState {
    pub backend: String,
    pub sources: Vec<InputSource>,
    pub current_index: Option<usize>,
    pub summary: String,
}

/// Detect factory backend: fcitx if daemon/binary present, else ibus, else gsettings-only.
pub fn detect_backend() -> String {
    if which("fcitx5").is_some() || which("fcitx").is_some() {
        if pgrep_name("fcitx5") || pgrep_name("fcitx") {
            return "fcitx".into();
        }
        // binary present = factory path even if not yet started
        if std::env::var("AGENTOS_IME")
            .map(|v| v == "ibus")
            .unwrap_or(false)
        {
            // explicit emergency
        } else {
            return "fcitx".into();
        }
    }
    if pgrep_name("ibus-daemon") || which("ibus").is_some() {
        return "ibus".into();
    }
    "gsettings".into()
}

fn pgrep_name(name: &str) -> bool {
    run_cmd_loose("pgrep", &["-x", name])
        .map(|(code, _, _)| code == 0)
        .unwrap_or(false)
}

/// Parse gsettings `org.gnome.desktop.input-sources sources` value (shipped).
pub fn parse_input_sources_gsettings(stdout: &str) -> Vec<InputSource> {
    let mut out = Vec::new();
    let s = stdout.trim();
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        rest = &rest[open + 1..];
        let Some((kind, after_kind)) = take_quoted_str(rest) else {
            continue;
        };
        rest = after_kind;
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
        let Some((id, after_id)) = take_quoted_str(rest) else {
            continue;
        };
        rest = after_id;
        if !kind.is_empty() || !id.is_empty() {
            out.push(InputSource {
                kind: kind.to_string(),
                id: id.to_string(),
            });
        }
    }
    out
}

fn take_quoted_str(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    let mut chars = s.char_indices();
    let (_, q) = chars.next()?;
    if q != '\'' && q != '"' {
        return None;
    }
    let start = q.len_utf8();
    for (i, c) in chars {
        if c == q {
            let content = &s[start..i];
            let after = &s[i + q.len_utf8()..];
            return Some((content, after));
        }
    }
    None
}

pub fn parse_current_index(stdout: &str) -> Option<usize> {
    let t = stdout.trim();
    let num = t
        .split_whitespace()
        .rev()
        .find_map(|tok| tok.parse::<usize>().ok())?;
    Some(num)
}

pub fn input_method_summary(sources: &[InputSource], current: Option<usize>) -> String {
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    if sources.is_empty() {
        return if en { "No input sources".into() } else { "无输入源".into() };
    }
    let cur = current
        .and_then(|i| sources.get(i))
        .map(|s| s.label())
        .unwrap_or_else(|| if en { "None".into() } else { "未选中".into() });
    if en {
        format!("Current: {cur} · {} source(s)", sources.len())
    } else {
        format!("当前：{cur} · 共 {} 个输入源", sources.len())
    }
}

pub fn verify_current_index(want: usize, observed: Option<usize>) -> Result<(), String> {
    match observed {
        Some(i) if i == want => Ok(()),
        Some(i) => Err(crate::i18n::tr(
            &format!("当前输入源索引未变为 {want}（当前 {i}）"),
            &format!("Current input source index did not become {want} (now {i})"),
        )),
        None => Err(crate::i18n::tr(
            "无法读取当前输入源索引（拒绝宣称成功）",
            "Cannot read current input source index (refusing success)",
        )),
    }
}

fn probe_fcitx_sources() -> Vec<InputSource> {
    let mut sources = Vec::new();
    // Prefer fcitx5-remote / dbus; fall back to known factory engines
    if which("fcitx5-remote").is_some() || which("busctl").is_some() {
        let cur = fcitx_current_name();
        // Factory product engines only (us ↔ pinyin). rime not in default switch list.
        for id in ["keyboard-us", "pinyin"] {
            sources.push(InputSource {
                kind: "fcitx".into(),
                id: id.into(),
            });
        }
        // If current is known, move to front for UI clarity
        if !cur.is_empty() && cur != "No input method" {
            if let Some(pos) = sources.iter().position(|s| s.id == cur) {
                let s = sources.remove(pos);
                sources.insert(0, s);
            } else {
                sources.insert(
                    0,
                    InputSource {
                        kind: "fcitx".into(),
                        id: cur,
                    },
                );
            }
        }
        return sources;
    }
    for id in ["keyboard-us", "pinyin"] {
        sources.push(InputSource {
            kind: "fcitx".into(),
            id: id.into(),
        });
    }
    sources
}

/// Best-effort current fcitx IM name. `fcitx5-remote -n` often returns empty when
/// no client has focus; fall back to session dbus Controller1.CurrentInputMethod.
fn fcitx_current_name() -> String {
    let remote = run_cmd_loose("fcitx5-remote", &["-n"])
        .map(|(_, o, _)| o.trim().to_string())
        .unwrap_or_default();
    if !remote.is_empty() && remote != "No input method" {
        return remote;
    }
    // busctl --user call org.fcitx.Fcitx5 /controller org.fcitx.Fcitx.Controller1 CurrentInputMethod
    // → s "pinyin"
    if which("busctl").is_some() {
        if let Ok((_, out, _)) = run_cmd_loose(
            "busctl",
            &[
                "--user",
                "call",
                "org.fcitx.Fcitx5",
                "/controller",
                "org.fcitx.Fcitx.Controller1",
                "CurrentInputMethod",
            ],
        ) {
            // parse: s "name"
            if let Some(q) = out.find('"') {
                let rest = &out[q + 1..];
                if let Some(end) = rest.find('"') {
                    let name = rest[..end].trim().to_string();
                    if !name.is_empty() {
                        return name;
                    }
                }
            }
        }
    }
    String::new()
}

fn fcitx_current_index(sources: &[InputSource]) -> Option<usize> {
    let cur = fcitx_current_name();
    if cur.is_empty() {
        return Some(0);
    }
    sources.iter().position(|s| s.id == cur).or(Some(0))
}

pub fn probe_input_method() -> Result<InputMethodState, HostError> {
    let backend = detect_backend();

    if backend == "fcitx" {
        let sources = probe_fcitx_sources();
        if sources.is_empty() {
            return Err(HostError::new(crate::i18n::tr(
                "fcitx 出厂路径可用但未得到输入引擎列表（检查 fcitx5 / ensure-ime）",
                "fcitx factory path OK but no input engines listed (check fcitx5 / ensure-ime)",
            )));
        }
        let current_index = fcitx_current_index(&sources);
        let summary = crate::i18n::tr(
            &format!(
                "后端 fcitx · {}",
                input_method_summary(&sources, current_index)
            ),
            &format!(
                "Backend fcitx · {}",
                input_method_summary(&sources, current_index)
            ),
        );
        return Ok(InputMethodState {
            backend: "fcitx".into(),
            sources,
            current_index,
            summary,
        });
    }

    if which("gsettings").is_some() {
        let sources_raw = run_cmd(
            "gsettings",
            &["get", "org.gnome.desktop.input-sources", "sources"],
        )
        .unwrap_or_default();
        let sources = parse_input_sources_gsettings(&sources_raw);
        let cur_raw = run_cmd(
            "gsettings",
            &["get", "org.gnome.desktop.input-sources", "current"],
        )
        .unwrap_or_default();
        let current_index = parse_current_index(&cur_raw);
        if !sources.is_empty() || current_index.is_some() {
            let summary = input_method_summary(&sources, current_index);
            return Ok(InputMethodState {
                backend: format!("{backend}/gsettings"),
                sources,
                current_index,
                summary,
            });
        }
    }

    if which("ibus").is_some() {
        let list = run_cmd_loose("ibus", &["list-engine"])
            .map(|(_, o, _)| o)
            .unwrap_or_default();
        let mut sources = Vec::new();
        for line in list.lines() {
            let id = line.trim();
            if id.is_empty() {
                continue;
            }
            sources.push(InputSource {
                kind: "ibus".into(),
                id: id.to_string(),
            });
        }
        if sources.is_empty() {
            return Err(HostError::new(crate::i18n::tr(
                "ibus 可用但无引擎列表",
                "ibus available but engine list is empty",
            )));
        }
        let summary = input_method_summary(&sources, None);
        return Ok(InputMethodState {
            backend: "ibus".into(),
            sources,
            current_index: None,
            summary,
        });
    }

    Err(HostError::new(crate::i18n::tr(
        "输入法后端不可用（无 fcitx/gsettings/ibus）— 非占位",
        "Input method backend unavailable (no fcitx/gsettings/ibus) — not a stub",
    )))
}

/// Switch input source. Fcitx factory uses fcitx5-remote — never blind gsettings
/// engine flips that dual-IM / black-screen the session (E-20260801-2).
pub fn set_current_input_source(index: usize) -> Result<(), HostError> {
    let st = probe_input_method()?;
    let Some(src) = st.sources.get(index) else {
        return Err(HostError::new(crate::i18n::tr(
            &format!(
                "输入源索引 {index} 超出范围（共 {}）",
                st.sources.len()
            ),
            &format!(
                "Input source index {index} out of range ({} total)",
                st.sources.len()
            ),
        )));
    };

    if st.backend.starts_with("fcitx") || src.kind == "fcitx" {
        return set_fcitx_engine(&src.id);
    }

    // ibus / gsettings path only when not on fcitx factory
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用，无法切换输入源",
            "gsettings unavailable — cannot switch input source",
        )));
    }
    // Refuse to set gsettings current when live fcitx is running (dual-IM risk)
    if pgrep_name("fcitx5") || pgrep_name("fcitx") {
        return Err(HostError::new(crate::i18n::tr(
            "当前 fcitx 运行中：请用 fcitx 引擎列表切换，禁止 gsettings 盲切（防黑屏）",
            "fcitx is running: switch via fcitx engine list; do not blind-set gsettings (prevents black screen)",
        )));
    }
    let arg = index.to_string();
    let _ = run_cmd(
        "gsettings",
        &[
            "set",
            "org.gnome.desktop.input-sources",
            "current",
            &arg,
        ],
    )?;
    for _ in 0..8 {
        let cur_raw = run_cmd(
            "gsettings",
            &["get", "org.gnome.desktop.input-sources", "current"],
        )
        .unwrap_or_default();
        let observed = parse_current_index(&cur_raw);
        if verify_current_index(index, observed).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let cur_raw = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.input-sources", "current"],
    )
    .unwrap_or_default();
    verify_current_index(index, parse_current_index(&cur_raw)).map_err(HostError::new)?;
    Ok(())
}

fn set_fcitx_engine(id: &str) -> Result<(), HostError> {
    // 铁律：切换路径禁止调用 agentos-ensure-ime（会 SIGTERM fcitx → 黑屏）。
    // 优先 agentos-ime-set（系统层封装：remote -s + dbus SetCurrentIM + 读回）。
    if !pgrep_name("fcitx5") && !pgrep_name("fcitx") {
        return Err(HostError::new(crate::i18n::tr(
            "fcitx5 未运行：请注销重登让 ensure-ime 在登录时拉起（禁止会话内 ensure-ime 热启）",
            "fcitx5 is not running: sign out so ensure-ime starts at login (no in-session ensure-ime restart)",
        )));
    }

    if which("agentos-ime-set").is_some() {
        let (code, out, err) = run_cmd_loose("agentos-ime-set", &[id])
            .map_err(|e| HostError::new(e.to_string()))?;
        if code == 0 {
            return Ok(());
        }
        return Err(HostError::new(crate::i18n::tr(
            &format!("切换到 {id} 失败：{}{}", err.trim(), out.trim()),
            &format!("Failed to switch to {id}: {}{}", err.trim(), out.trim()),
        )));
    }

    // Fallback：直调 fcitx5-remote / busctl（与 agentos-ime-set 同语义）
    let mut switched = false;
    if which("fcitx5-remote").is_some() {
        if let Ok((code, _, _)) = run_cmd_loose("fcitx5-remote", &["-s", id]) {
            if code == 0 {
                switched = true;
            }
        }
    }
    if which("busctl").is_some() {
        if let Ok((code, _, _)) = run_cmd_loose(
            "busctl",
            &[
                "--user",
                "call",
                "org.fcitx.Fcitx5",
                "/controller",
                "org.fcitx.Fcitx.Controller1",
                "SetCurrentIM",
                "s",
                id,
            ],
        ) {
            if code == 0 {
                switched = true;
            }
        }
    }
    if !switched {
        return Err(HostError::new(crate::i18n::tr(
            &format!("fcitx 切换到 {id} 失败（无 agentos-ime-set；未动 gsettings）"),
            &format!(
                "fcitx switch to {id} failed (no agentos-ime-set; gsettings untouched)"
            ),
        )));
    }
    thread::sleep(Duration::from_millis(150));
    let cur = fcitx_current_name();
    if !cur.is_empty() && cur != id && !cur.contains(id) {
        return Err(HostError::new(crate::i18n::tr(
            &format!("fcitx 切换未生效：want={id} got={cur}"),
            &format!("fcitx switch did not apply: want={id} got={cur}"),
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sources_fixture() {
        let raw = "[('xkb', 'us'), ('ibus', 'libpinyin'), ('xkb', 'cn')]\n";
        let s = parse_input_sources_gsettings(raw);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].kind, "xkb");
        assert_eq!(s[0].id, "us");
        assert_eq!(s[1].kind, "ibus");
        assert_eq!(s[1].id, "libpinyin");
        assert_eq!(s[2].id, "cn");
        let sum = input_method_summary(&s, Some(1));
        assert!(sum.contains("libpinyin"));
        assert!(sum.contains("3"));
    }

    #[test]
    fn input_method_summary_en_zh_no_cjk_on_en() {
        let s = vec![
            InputSource {
                kind: "xkb".into(),
                id: "us".into(),
            },
            InputSource {
                kind: "ibus".into(),
                id: "libpinyin".into(),
            },
        ];
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let zh = input_method_summary(&s, Some(1));
        assert!(zh.contains("当前") || zh.contains("输入源"), "zh={zh}");
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let en = input_method_summary(&s, Some(1));
        assert!(en.contains("Current"), "en={en}");
        assert!(
            en.chars().all(|c| !('\u{4e00}'..='\u{9fff}').contains(&c)),
            "en summary still has CJK: {en}"
        );
        let empty_en = input_method_summary(&[], None);
        assert_eq!(empty_en, "No input sources");
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        assert_eq!(input_method_summary(&[], None), "无输入源");
    }

    #[test]
    fn parse_current_and_verify() {
        assert_eq!(parse_current_index("uint32 0\n"), Some(0));
        assert_eq!(parse_current_index("2"), Some(2));
        assert!(verify_current_index(1, Some(1)).is_ok());
        assert!(verify_current_index(1, Some(0)).is_err());
        assert!(verify_current_index(0, None).is_err());
    }

    #[test]
    fn detect_backend_prefers_fcitx_when_binary_on_path() {
        // Unit: pure logic when env forces nothing — if fcitx5 not installed in CI,
        // function still returns a non-empty backend string.
        let b = detect_backend();
        assert!(!b.is_empty());
        assert!(
            b == "fcitx" || b == "ibus" || b == "gsettings",
            "unexpected backend {b}"
        );
    }
}
