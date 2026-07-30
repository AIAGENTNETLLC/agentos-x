//! Input method / input sources — gsettings + ibus/fcitx probe (shipped).
//! True linkage: set current source → re-read must match want.

use super::common::{run_cmd, run_cmd_loose, which, HostError};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputSource {
    /// Engine family: xkb / ibus / fcitx / …
    pub kind: String,
    /// Layout or engine id (e.g. us, libpinyin).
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputMethodState {
    pub backend: String,
    pub sources: Vec<InputSource>,
    pub current_index: Option<usize>,
    pub summary: String,
}

/// Parse gsettings `org.gnome.desktop.input-sources sources` value (shipped).
/// Accepts forms like: `[('xkb', 'us'), ('ibus', 'libpinyin')]` or `@a(ss) [...]`.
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
        // skip comma / whitespace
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

/// Consume a leading `'…'` or `"…"` string; return (content, remainder after closing quote).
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

/// Parse `gsettings get … current` → uint32 N or bare integer.
pub fn parse_current_index(stdout: &str) -> Option<usize> {
    let t = stdout.trim();
    let num = t
        .split_whitespace()
        .rev()
        .find_map(|tok| tok.parse::<usize>().ok())?;
    Some(num)
}

pub fn input_method_summary(sources: &[InputSource], current: Option<usize>) -> String {
    if sources.is_empty() {
        return "无输入源".into();
    }
    let cur = current
        .and_then(|i| sources.get(i))
        .map(|s| s.label())
        .unwrap_or_else(|| "未选中".into());
    format!("当前：{cur} · 共 {} 个输入源", sources.len())
}

/// Pure: after set, current index must equal want.
pub fn verify_current_index(want: usize, observed: Option<usize>) -> Result<(), String> {
    match observed {
        Some(i) if i == want => Ok(()),
        Some(i) => Err(format!("当前输入源索引未变为 {want}（当前 {i}）")),
        None => Err("无法读取当前输入源索引（拒绝宣称成功）".into()),
    }
}

pub fn probe_input_method() -> Result<InputMethodState, HostError> {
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
        if sources.is_empty() && current_index.is_none() {
            // try ibus list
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
                if !sources.is_empty() {
                    let summary = input_method_summary(&sources, None);
                    return Ok(InputMethodState {
                        backend: "ibus/list-engine".into(),
                        sources,
                        current_index: None,
                        summary,
                    });
                }
            }
            return Err(HostError::new(
                "输入法后端未返回输入源（gsettings input-sources 为空）",
            ));
        }
        let summary = input_method_summary(&sources, current_index);
        return Ok(InputMethodState {
            backend: "gsettings/org.gnome.desktop.input-sources".into(),
            sources,
            current_index,
            summary,
        });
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
            return Err(HostError::new("ibus 可用但无引擎列表"));
        }
        let summary = input_method_summary(&sources, None);
        return Ok(InputMethodState {
            backend: "ibus".into(),
            sources,
            current_index: None,
            summary,
        });
    }
    Err(HostError::new(
        "输入法后端不可用（无 gsettings input-sources / ibus）— 非占位",
    ))
}

/// Switch current input source index with post-verify (gsettings).
pub fn set_current_input_source(index: usize) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new("gsettings 不可用，无法切换输入源"));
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
    fn parse_current_and_verify() {
        assert_eq!(parse_current_index("uint32 0\n"), Some(0));
        assert_eq!(parse_current_index("2"), Some(2));
        assert!(verify_current_index(1, Some(1)).is_ok());
        assert!(verify_current_index(1, Some(0)).is_err());
        assert!(verify_current_index(0, None).is_err());
    }
}
