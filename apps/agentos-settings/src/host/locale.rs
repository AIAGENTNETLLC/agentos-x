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
    } else if system.is_empty() || env_lang.is_empty() {
        None
    } else {
        Some(format!(
            "系统语言已设为 {}，当前会话仍为 {} — 完整界面语言需注销后生效",
            locale_display_name(system),
            locale_display_name(env_lang)
        ))
    }
}

/// Product label for a locale id (keep id for advanced rows when unknown).
pub fn locale_display_name(locale: &str) -> String {
    let base = locale
        .split('.')
        .next()
        .unwrap_or(locale)
        .trim();
    match base {
        "zh_CN" => "简体中文".into(),
        "zh_TW" | "zh_HK" => "繁体中文".into(),
        "en_US" => "英语（美国）".into(),
        "en_GB" => "英语（英国）".into(),
        "ja_JP" => "日本語".into(),
        "ko_KR" => "한국어".into(),
        "C" | "POSIX" => "C（兼容）".into(),
        _ if locale.is_empty() || locale == "(unset)" => "未设置".into(),
        _ => locale.to_string(),
    }
}

/// Product label for X11 / VC keyboard layout id.
pub fn layout_display_name(layout: &str) -> String {
    let first = layout.split(',').next().unwrap_or(layout).trim();
    match first {
        "cn" => "中文".into(),
        "us" => "英语（美国）".into(),
        "jp" => "日本語".into(),
        "kr" => "한국어".into(),
        "gb" => "英语（英国）".into(),
        "de" => "Deutsch".into(),
        "fr" => "Français".into(),
        "" | "(unset)" => "未设置".into(),
        _ => first.to_string(),
    }
}

/// LANGUAGE / LC_* companion tags for a locale id (product pure).
pub fn language_env_for_locale(locale: &str) -> String {
    let base = locale.split('.').next().unwrap_or(locale).trim();
    match base {
        "zh_CN" | "zh_SG" => "zh_CN:zh:en".into(),
        "zh_TW" | "zh_HK" => "zh_TW:zh:en".into(),
        "en_US" | "en_GB" | "en_AU" | "en_CA" => "en".into(),
        "ja_JP" => "ja:en".into(),
        "ko_KR" => "ko:en".into(),
        "C" | "POSIX" => "C".into(),
        other if !other.is_empty() => other.split('_').next().unwrap_or(other).to_string(),
        _ => String::new(),
    }
}

/// Pure body for user `environment.d` locale conf (testable).
/// Never emits bare `LC_CTYPE=UTF-8`.
pub fn user_locale_env_body(locale: &str) -> String {
    let language = language_env_for_locale(locale);
    format!(
        "LANG={locale}\nLANGUAGE={language}\nLC_MESSAGES={locale}\nLC_CTYPE={locale}\nLC_TIME={locale}\nLC_NUMERIC={locale}\nLC_MONETARY={locale}\n"
    )
}

/// Write user session locale so GNOME shell / next login follow the switch.
/// Fixes hybrid mess: system en_US + environment.d zh + invalid LC_CTYPE=UTF-8.
pub fn write_user_locale_env(locale: &str) -> Result<(), HostError> {
    let home = std::env::var("HOME").map_err(|_| HostError::new("无 HOME，无法写入用户语言"))?;
    let dir = std::path::Path::new(&home).join(".config/environment.d");
    std::fs::create_dir_all(&dir)
        .map_err(|e| HostError::new(format!("无法创建 environment.d：{e}")))?;
    let body = user_locale_env_body(locale);
    let path = dir.join("00-agentos-locale.conf");
    std::fs::write(&path, body)
        .map_err(|e| HostError::new(format!("无法写入用户语言配置：{e}")))?;
    Ok(())
}

/// Set system + user locale so language actually follows the switch (store match).
/// Does not claim this process's UI chrome flipped without re-login.
pub fn set_system_locale(locale: &str) -> Result<(), HostError> {
    if which("localectl").is_none() {
        return Err(HostError::new("localectl 不可用，无法设置系统区域"));
    }
    if locale.is_empty() || locale.contains(' ') {
        return Err(HostError::new("非法 locale"));
    }
    let language = language_env_for_locale(locale);
    // Full LC_* so clock / shell get valid categories (never bare LC_CTYPE=UTF-8).
    let mut args: Vec<String> = vec![
        "set-locale".into(),
        format!("LANG={locale}"),
        format!("LC_MESSAGES={locale}"),
        format!("LC_TIME={locale}"),
        format!("LC_CTYPE={locale}"),
    ];
    if !language.is_empty() {
        args.push(format!("LANGUAGE={language}"));
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let _ = run_cmd("localectl", &arg_refs)?;
    // User session projection (GNOME top bar / apps pick this up on next login)
    let _ = write_user_locale_env(locale);
    // GNOME region schema
    if which("gsettings").is_some() {
        let _ = run_cmd(
            "gsettings",
            &["set", "org.gnome.system.locale", "region", locale],
        );
    }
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
        "系统语言未变为 {locale}（读回 {last}）— 拒绝宣称成功"
    )))
}

/// Pure: X11 layout string match (first token).
pub fn verify_x11_layout(want: &str, observed: &str) -> Result<(), String> {
    let w = want.trim();
    let o = observed.trim();
    if o.is_empty() {
        return Err("无法读取 X11 键盘布局（拒绝宣称成功）".into());
    }
    // localectl may return "cn" or "cn,us"
    if o == w || o.split(',').next().map(|s| s.trim()) == Some(w) {
        Ok(())
    } else {
        Err(format!("键盘布局未变为 {w}（当前 {o}）"))
    }
}

/// Parse `localectl list-locales` lines into cleaned locale ids.
pub fn parse_locale_list(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        // skip header noise
        if t.contains(' ') && !t.contains('.') {
            continue;
        }
        out.push(t.to_string());
    }
    out
}

/// Common product locales always offered even if list-locales is sparse.
pub fn curated_locales() -> &'static [&'static str] {
    &[
        "zh_CN.UTF-8",
        "zh_TW.UTF-8",
        "en_US.UTF-8",
        "en_GB.UTF-8",
        "ja_JP.UTF-8",
        "ko_KR.UTF-8",
        "C.UTF-8",
    ]
}

/// List system locales (host); falls back to curated list on failure.
pub fn list_system_locales() -> Vec<String> {
    if which("localectl").is_some() {
        if let Ok(out) = run_cmd("localectl", &["list-locales"]) {
            let mut v = parse_locale_list(&out);
            if !v.is_empty() {
                // ensure curated appear first when present
                let mut ordered = Vec::new();
                for c in curated_locales() {
                    if v.iter().any(|x| x == c) {
                        ordered.push((*c).to_string());
                    }
                }
                for x in v {
                    if !ordered.iter().any(|o| o == &x) {
                        ordered.push(x);
                    }
                }
                return ordered;
            }
        }
    }
    curated_locales().iter().map(|s| (*s).to_string()).collect()
}

/// Set X11 keymap layout with post-verify (localectl set-x11-keymap).
pub fn set_x11_layout(layout: &str) -> Result<(), HostError> {
    if which("localectl").is_none() {
        return Err(HostError::new("localectl 不可用，无法设置键盘布局"));
    }
    let layout = layout.trim();
    if layout.is_empty() || layout.contains(' ') {
        return Err(HostError::new("非法键盘布局 id"));
    }
    let _ = run_cmd("localectl", &["set-x11-keymap", layout])?;
    let mut last = String::new();
    for _ in 0..10 {
        match probe_locale() {
            Ok(st) => {
                last = st.x11_layout.clone();
                if verify_x11_layout(layout, &st.x11_layout).is_ok() {
                    return Ok(());
                }
            }
            Err(_) => {}
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(HostError::new(format!(
        "键盘布局未变为 {layout}（读回 {last}）— 拒绝宣称成功"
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
        assert!(note.contains("注销"));
        assert!(note.contains("简体中文"));
        assert!(locale_session_note("zh_CN.UTF-8", "zh_CN.UTF-8").is_none());
        assert_eq!(locale_display_name("zh_CN.UTF-8"), "简体中文");
        assert_eq!(layout_display_name("cn"), "中文");
        assert_eq!(layout_display_name("(unset)"), "未设置");
        assert_eq!(language_env_for_locale("zh_CN.UTF-8"), "zh_CN:zh:en");
        assert_eq!(language_env_for_locale("en_US.UTF-8"), "en");
        let body = user_locale_env_body("en_US.UTF-8");
        assert!(body.contains("LC_CTYPE=en_US.UTF-8"));
        assert!(!body.contains("LC_CTYPE=UTF-8\n") && !body.contains("LC_CTYPE=UTF-8"));
        assert!(body.contains("LANG=en_US.UTF-8"));
        let body_zh = user_locale_env_body("zh_CN.UTF-8");
        assert!(body_zh.contains("LC_CTYPE=zh_CN.UTF-8"));
        assert!(body_zh.contains("LANGUAGE=zh_CN:zh:en"));
    }

    #[test]
    fn parse_locale_list_and_layout_verify() {
        let raw = "C.UTF-8\nen_US.UTF-8\nzh_CN.UTF-8\n";
        let v = parse_locale_list(raw);
        assert!(v.iter().any(|x| x == "zh_CN.UTF-8"));
        assert!(verify_x11_layout("cn", "cn").is_ok());
        assert!(verify_x11_layout("cn", "cn,us").is_ok());
        assert!(verify_x11_layout("us", "cn").is_err());
        assert!(!curated_locales().is_empty());
    }
}
