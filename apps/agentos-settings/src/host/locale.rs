//! Language & region — localectl / locale env (shipped).
//! True linkage: set → re-read system locale; process LANG may lag (session honesty).

use super::common::{run_cmd, which, HostError};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleState {
    pub backend: String,
    pub system_locale: String,
    pub vc_keymap: String,
    pub x11_layout: String,
    pub lang_env: String,
    pub summary: String,
}

/// Parse `localectl status` (shipped).
pub fn parse_localectl_status(stdout: &str) -> LocaleState {
    let mut system_locale = String::new();
    let mut vc_keymap = String::new();
    let mut x11_layout = String::new();
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("System Locale:") {
            system_locale = rest.trim().to_string();
            // may be LANG=zh_CN.UTF-8
            if let Some(v) = rest.trim().strip_prefix("LANG=") {
                system_locale = v.to_string();
            } else if let Some((_, v)) = rest.split_once("LANG=") {
                system_locale = v
                    .split(|c: char| c == ',' || c == ' ' || c == ';')
                    .next()
                    .unwrap_or(v)
                    .trim()
                    .to_string();
            }
        } else if let Some(rest) = t.strip_prefix("VC Keymap:") {
            vc_keymap = rest.trim().to_string();
        } else if let Some(rest) = t.strip_prefix("X11 Layout:") {
            x11_layout = rest.trim().to_string();
        }
    }
    let lang_env = std::env::var("LANG").unwrap_or_default();
    let summary = locale_summary(&system_locale, &lang_env, &x11_layout);
    LocaleState {
        backend: "localectl".into(),
        system_locale,
        vc_keymap,
        x11_layout,
        lang_env,
        summary,
    }
}

pub fn locale_summary(system: &str, env_lang: &str, layout: &str) -> String {
    let loc = if !system.is_empty() {
        system
    } else if !env_lang.is_empty() {
        env_lang
    } else {
        "?"
    };
    if layout.is_empty() {
        format!("区域：{loc}")
    } else {
        format!("区域：{loc} · 键盘：{layout}")
    }
}

pub fn probe_locale() -> Result<LocaleState, HostError> {
    if which("localectl").is_some() {
        let out = run_cmd("localectl", &["status"]).or_else(|_| run_cmd("localectl", &[]))?;
        let mut st = parse_localectl_status(&out);
        st.backend = "localectl".into();
        if st.lang_env.is_empty() {
            st.lang_env = std::env::var("LANG").unwrap_or_default();
        }
        st.summary = locale_summary(&st.system_locale, &st.lang_env, &st.x11_layout);
        return Ok(st);
    }
    let lang = std::env::var("LANG").unwrap_or_default();
    if lang.is_empty() {
        return Err(HostError::new(
            "语言区域后端不可用（无 localectl 且 LANG 未设置）",
        ));
    }
    Ok(LocaleState {
        backend: "env/LANG".into(),
        system_locale: lang.clone(),
        vc_keymap: String::new(),
        x11_layout: String::new(),
        lang_env: lang.clone(),
        summary: locale_summary(&lang, &lang, ""),
    })
}

/// Pure: system locale from host must match want exactly.
pub fn verify_system_locale(want: &str, observed: &str) -> Result<(), String> {
    let obs = observed.trim();
    let want = want.trim();
    if obs.is_empty() {
        return Err("无法读取系统 locale（拒绝宣称成功）".into());
    }
    if obs == want {
        Ok(())
    } else {
        Err(format!("系统 locale 未变为 {want}（当前 {obs}）"))
    }
}

/// Whether process env LANG already matches system locale (session honesty).
pub fn process_lang_matches_system(system: &str, env_lang: &str) -> bool {
    if system.is_empty() || env_lang.is_empty() {
        return false;
    }
    env_lang == system
}

/// Honest note when system locale differs from this process LANG.
pub fn locale_session_note(system: &str, env_lang: &str) -> Option<String> {
    if process_lang_matches_system(system, env_lang) {
        None
    } else {
        Some(format!(
            "系统 locale 为 {system}；本进程 LANG={env_lang} — 完整界面语言可能需重新登录"
        ))
    }
}

/// Set system locale LANG=... with post-verify (requires privileges on real systems).
/// Does not claim this process's UI language flipped — only system store match.
pub fn set_system_locale(locale: &str) -> Result<(), HostError> {
    if which("localectl").is_none() {
        return Err(HostError::new("localectl 不可用，无法设置系统区域"));
    }
    if locale.is_empty() || locale.contains(' ') {
        return Err(HostError::new("非法 locale"));
    }
    let arg = format!("LANG={locale}");
    let _ = run_cmd("localectl", &["set-locale", &arg])?;
    let mut last = String::new();
    for _ in 0..10 {
        match probe_locale() {
            Ok(st) => {
                last = st.system_locale.clone();
                if verify_system_locale(locale, &st.system_locale).is_ok() {
                    return Ok(());
                }
            }
            Err(_) => {}
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(HostError::new(format!(
        "系统 locale 未变为 {locale}（读回 {last}）— 拒绝宣称成功"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_localectl_fixture() {
        let raw = "\
   System Locale: LANG=zh_CN.UTF-8
       VC Keymap: cn
      X11 Layout: cn
";
        let st = parse_localectl_status(raw);
        assert_eq!(st.system_locale, "zh_CN.UTF-8");
        assert_eq!(st.vc_keymap, "cn");
        assert_eq!(st.x11_layout, "cn");
        assert!(st.summary.contains("zh_CN"));
    }

    #[test]
    fn verify_locale_and_session_honesty() {
        assert!(verify_system_locale("zh_CN.UTF-8", "zh_CN.UTF-8").is_ok());
        assert!(verify_system_locale("zh_CN.UTF-8", "en_US.UTF-8").is_err());
        assert!(verify_system_locale("zh_CN.UTF-8", "").is_err());
        assert!(process_lang_matches_system("zh_CN.UTF-8", "zh_CN.UTF-8"));
        assert!(!process_lang_matches_system("zh_CN.UTF-8", "en_US.UTF-8"));
        let note = locale_session_note("zh_CN.UTF-8", "en_US.UTF-8").expect("note");
        assert!(note.contains("重新登录"));
        assert!(locale_session_note("zh_CN.UTF-8", "zh_CN.UTF-8").is_none());
    }
}
