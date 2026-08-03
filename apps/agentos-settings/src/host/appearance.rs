//! Appearance — gsettings color-scheme (shipped).
//! True linkage: set → get must match want.

use super::common::{run_cmd, run_cmd_session, which, HostError};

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
    /// F2: 当前壁纸（绝对路径；空串=未知）。
    pub wallpaper: String,
    /// F2: 可选壁纸（/usr/share/backgrounds 下 png/jpg/svg，已排序）。
    pub wallpapers: Vec<String>,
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

/// F2: gsettings picture-uri 输出 → 绝对路径（'file:///x/y.png' → /x/y.png；纯函数）。
pub fn parse_picture_uri(stdout: &str) -> String {
    let t = stdout.trim().trim_matches('\'').trim_matches('"');
    t.strip_prefix("file://").unwrap_or(t).to_string()
}

/// F2: 壁纸人性化名（P3：禁裸文件名上桌；纯函数）。
/// 已知产品图给中文名，未知回落到去扩展名的文件名。
pub fn wallpaper_display_name(path: &str) -> String {
    let stem = std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path);
    match stem {
        "agentos-default" => "AgentOS 默认".into(),
        "agentos-light" => "AgentOS 浅色".into(),
        "wallpaper" => "AgentOS X 壁纸".into(),
        "adwaita-l" => "Adwaita（亮）".into(),
        "adwaita-d" => "Adwaita（暗）".into(),
        other => other.to_string(),
    }
}

/// F2: 枚举系统壁纸（/usr/share/backgrounds 递归一层，png/jpg/svg，路径排序）。
pub fn list_wallpapers() -> Vec<String> {
    let root = std::path::Path::new("/usr/share/backgrounds");
    let mut out: Vec<String> = Vec::new();
    let mut dirs: Vec<std::path::PathBuf> = vec![root.to_path_buf()];
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            }
        }
    }
    for d in &dirs {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                let ok = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| matches!(x.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "svg"))
                    .unwrap_or(false);
                if ok {
                    if let Some(s) = p.to_str() {
                        out.push(s.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// F2: 设置壁纸（picture-uri + picture-uri-dark 同步；真联动：回读必须等于 want）。
pub fn set_wallpaper(path: &str) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new("gsettings 不可用，无法设置壁纸"));
    }
    let uri = format!("file://{path}");
    for key in ["picture-uri", "picture-uri-dark"] {
        run_cmd_session(
            "gsettings",
            &["set", "org.gnome.desktop.background", key, &uri],
        )?;
    }
    let got = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.background", "picture-uri"],
    )
    .unwrap_or_default();
    let observed = parse_picture_uri(&got);
    if observed != path {
        return Err(HostError::new(format!(
            "壁纸未生效（当前 {}）",
            wallpaper_display_name(&observed)
        )));
    }
    Ok(())
}

pub fn probe_appearance() -> Result<AppearanceState, HostError> {
    if which("gsettings").is_none() {
        if let Ok(t) = std::env::var("GTK_THEME") {
            if !t.is_empty() {
                return Ok(AppearanceState {
                    backend: "env/GTK_THEME".into(),
                    color_scheme: None,
                    gtk_theme: t.clone(),
                    wallpaper: String::new(),
                    wallpapers: Vec::new(),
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
    // F2: 壁纸（读失败不致命——配色仍是主状态）
    let wallpaper = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.background", "picture-uri"],
    )
    .map(|s| parse_picture_uri(&s))
    .unwrap_or_default();
    let wallpapers = list_wallpapers();
    Ok(AppearanceState {
        backend: "gsettings/org.gnome.desktop.interface".into(),
        color_scheme,
        gtk_theme: theme,
        wallpaper,
        wallpapers,
        summary,
    })
}

pub fn set_color_scheme(scheme: ColorScheme) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new("gsettings 不可用，无法设置配色"));
    }
    let _ = run_cmd_session(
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
    let _ = run_cmd_session(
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

    #[test]
    fn picture_uri_parsed() {
        assert_eq!(
            parse_picture_uri("'file:///usr/share/backgrounds/agentos/agentos-default.svg'\n"),
            "/usr/share/backgrounds/agentos/agentos-default.svg"
        );
        assert_eq!(parse_picture_uri("''"), "");
    }

    #[test]
    fn wallpaper_names_humanized() {
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/agentos/agentos-default.svg"),
            "AgentOS 默认"
        );
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/agentos-x/wallpaper.png"),
            "AgentOS X 壁纸"
        );
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/gnome/adwaita-l.jpg"),
            "Adwaita（亮）"
        );
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/custom/my-photo.jpg"),
            "my-photo"
        );
    }
}
