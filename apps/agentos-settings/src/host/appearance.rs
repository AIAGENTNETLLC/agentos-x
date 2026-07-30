//! Appearance — gsettings color-scheme (shipped).
//! True linkage: set → get must match want.

use super::common::{run_cmd, which, HostError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorScheme {
    Default,
    PreferDark,
    PreferLight,
}

impl ColorScheme {
    pub fn as_gsettings(self) -> &'static str {
        match self {
            ColorScheme::Default => "default",
            ColorScheme::PreferDark => "prefer-dark",
            ColorScheme::PreferLight => "prefer-light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ColorScheme::Default => "默认",
            ColorScheme::PreferDark => "深色",
            ColorScheme::PreferLight => "浅色",
        }
    }
}

/// Chrome mode for Settings window itself (not a toast).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeMode {
    Dark,
    Light,
}

/// Pure: map host scheme → Settings chrome mode.
pub fn scheme_to_chrome_mode(scheme: Option<ColorScheme>) -> ChromeMode {
    match scheme {
        Some(ColorScheme::PreferLight) => ChromeMode::Light,
        Some(ColorScheme::PreferDark) | Some(ColorScheme::Default) | None => ChromeMode::Dark,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppearanceState {
    pub backend: String,
    pub color_scheme: Option<ColorScheme>,
    pub gtk_theme: String,
    pub summary: String,
}

pub fn parse_color_scheme(stdout: &str) -> Option<ColorScheme> {
    let t = stdout.trim().trim_matches('\'').to_ascii_lowercase();
    if t.contains("prefer-dark") {
        Some(ColorScheme::PreferDark)
    } else if t.contains("prefer-light") {
        Some(ColorScheme::PreferLight)
    } else if t.contains("default") || t == "default" {
        Some(ColorScheme::Default)
    } else if t.is_empty() {
        None
    } else {
        Some(ColorScheme::Default)
    }
}

pub fn parse_gsettings_string(stdout: &str) -> String {
    stdout
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .to_string()
}

pub fn appearance_summary(scheme: Option<ColorScheme>, theme: &str) -> String {
    let s = scheme.map(|c| c.label()).unwrap_or("?");
    // Product copy: do not surface raw GTK theme ids when they contradict the scheme
    // (e.g. prefer-light + Yaru-dark). Prefer human scheme only; theme only if aligned.
    match scheme {
        Some(ColorScheme::PreferLight) if theme.to_ascii_lowercase().contains("dark") => {
            format!("外观：{s}（桌面控件主题待同步）")
        }
        Some(ColorScheme::PreferDark)
            if !theme.is_empty() && !theme.to_ascii_lowercase().contains("dark") =>
        {
            format!("外观：{s}（桌面控件主题待同步）")
        }
        _ if theme.is_empty() => format!("外观：{s}"),
        _ => format!("外观：{s}"),
    }
}

/// GTK theme name to pair with color-scheme (Ubuntu Yaru).
pub fn gtk_theme_for_scheme(scheme: ColorScheme) -> &'static str {
    match scheme {
        ColorScheme::PreferDark => "Yaru-dark",
        ColorScheme::PreferLight | ColorScheme::Default => "Yaru",
    }
}

/// Pure verify: observed scheme must equal want.
pub fn verify_color_scheme(want: ColorScheme, observed: Option<ColorScheme>) -> Result<(), String> {
    match observed {
        Some(o) if o == want => Ok(()),
        Some(o) => Err(format!(
            "配色未变为 {}（当前 {}）",
            want.label(),
            o.label()
        )),
        None => Err("无法读取 color-scheme（拒绝宣称成功）".into()),
    }
}

pub fn probe_appearance() -> Result<AppearanceState, HostError> {
    if which("gsettings").is_none() {
        if let Ok(t) = std::env::var("GTK_THEME") {
            if !t.is_empty() {
                return Ok(AppearanceState {
                    backend: "env/GTK_THEME".into(),
                    color_scheme: None,
                    gtk_theme: t.clone(),
                    summary: appearance_summary(None, &t),
                });
            }
        }
        return Err(HostError::new(
            "外观后端不可用（无 gsettings）— 桌面 schema 未装或不在 GNOME 会话",
        ));
    }
    let scheme_raw = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "color-scheme"],
    )
    .unwrap_or_default();
    let color_scheme = parse_color_scheme(&scheme_raw);
    let theme = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "gtk-theme"],
    )
    .map(|s| parse_gsettings_string(&s))
    .unwrap_or_default();
    let summary = appearance_summary(color_scheme, &theme);
    Ok(AppearanceState {
        backend: "gsettings/org.gnome.desktop.interface".into(),
        color_scheme,
        gtk_theme: theme,
        summary,
    })
}

pub fn set_color_scheme(scheme: ColorScheme) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new("gsettings 不可用，无法设置配色"));
    }
    let _ = run_cmd(
        "gsettings",
        &[
            "set",
            "org.gnome.desktop.interface",
            "color-scheme",
            scheme.as_gsettings(),
        ],
    )?;
    // Keep gtk-theme aligned so product never shows 浅色 + Yaru-dark.
    let gtk = gtk_theme_for_scheme(scheme);
    let _ = run_cmd(
        "gsettings",
        &["set", "org.gnome.desktop.interface", "gtk-theme", gtk],
    );
    // post-condition: must read back color-scheme
    let got = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "color-scheme"],
    )
    .unwrap_or_default();
    let observed = parse_color_scheme(&got);
    verify_color_scheme(scheme, observed).map_err(HostError::new)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scheme_and_theme() {
        assert_eq!(
            parse_color_scheme("'prefer-dark'\n"),
            Some(ColorScheme::PreferDark)
        );
        assert_eq!(
            parse_color_scheme("'prefer-light'"),
            Some(ColorScheme::PreferLight)
        );
        assert_eq!(parse_color_scheme("'default'"), Some(ColorScheme::Default));
        assert!(appearance_summary(Some(ColorScheme::PreferDark), "Adwaita").contains("深色"));
    }

    #[test]
    fn chrome_mode_from_scheme() {
        assert_eq!(
            scheme_to_chrome_mode(Some(ColorScheme::PreferLight)),
            ChromeMode::Light
        );
        assert_eq!(
            scheme_to_chrome_mode(Some(ColorScheme::PreferDark)),
            ChromeMode::Dark
        );
        assert_eq!(
            scheme_to_chrome_mode(Some(ColorScheme::Default)),
            ChromeMode::Dark
        );
        assert_eq!(scheme_to_chrome_mode(None), ChromeMode::Dark);
    }

    #[test]
    fn verify_scheme_match_only() {
        assert!(verify_color_scheme(
            ColorScheme::PreferLight,
            Some(ColorScheme::PreferLight)
        )
        .is_ok());
        assert!(verify_color_scheme(
            ColorScheme::PreferLight,
            Some(ColorScheme::PreferDark)
        )
        .is_err());
        assert!(verify_color_scheme(ColorScheme::PreferDark, None).is_err());
    }
}
