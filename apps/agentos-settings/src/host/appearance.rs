//! Appearance — gsettings color-scheme / gtk-theme (shipped).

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppearanceState {
    pub backend: String,
    pub color_scheme: Option<ColorScheme>,
    pub gtk_theme: String,
    pub summary: String,
}

/// Parse `gsettings get org.gnome.desktop.interface color-scheme` (shipped).
pub fn parse_color_scheme(stdout: &str) -> Option<ColorScheme> {
    let t = stdout.trim().trim_matches('\'').to_ascii_lowercase();
    if t.contains("prefer-dark") {
        Some(ColorScheme::PreferDark)
    } else if t.contains("prefer-light") {
        Some(ColorScheme::PreferLight)
    } else if t.contains("default") || t == "\'default\'" || t == "default" {
        Some(ColorScheme::Default)
    } else if t.is_empty() {
        None
    } else {
        Some(ColorScheme::Default)
    }
}

/// Parse gsettings string value `'Adwaita-dark'` (shipped).
pub fn parse_gsettings_string(stdout: &str) -> String {
    stdout
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .to_string()
}

pub fn appearance_summary(scheme: Option<ColorScheme>, theme: &str) -> String {
    let s = scheme.map(|c| c.label()).unwrap_or("?");
    if theme.is_empty() {
        format!("配色：{s}")
    } else {
        format!("配色：{s} · 主题：{theme}")
    }
}

pub fn probe_appearance() -> Result<AppearanceState, HostError> {
    if which("gsettings").is_none() {
        // Fallback: read GTK_THEME env as real host signal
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
        assert_eq!(parse_gsettings_string("'Adwaita'\n"), "Adwaita");
        assert!(appearance_summary(Some(ColorScheme::PreferDark), "Adwaita").contains("深色"));
    }
}
