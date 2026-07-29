//! Language & region — localectl / locale env (shipped).

use super::common::{run_cmd, which, HostError};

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

/// Set system locale LANG=... (requires privileges on real systems).
pub fn set_system_locale(locale: &str) -> Result<(), HostError> {
    if which("localectl").is_none() {
        return Err(HostError::new("localectl 不可用，无法设置系统区域"));
    }
    if locale.is_empty() || locale.contains(' ') {
        return Err(HostError::new("非法 locale"));
    }
    let arg = format!("LANG={locale}");
    let _ = run_cmd("localectl", &["set-locale", &arg])?;
    Ok(())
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
}
