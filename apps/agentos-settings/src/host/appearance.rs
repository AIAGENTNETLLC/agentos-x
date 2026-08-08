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
        use crate::i18n::UiLang;
        match (crate::i18n::ui_lang(), self) {
            (UiLang::Zh, ColorScheme::Default) => "默认",
            (UiLang::Zh, ColorScheme::PreferDark) => "深色",
            (UiLang::Zh, ColorScheme::PreferLight) => "浅色",
            (UiLang::En, ColorScheme::Default) => "Default",
            (UiLang::En, ColorScheme::PreferDark) => "Dark",
            (UiLang::En, ColorScheme::PreferLight) => "Light",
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
    /// F3: 壁纸缩略图（原路径 → RGBA；worker 解码，UI 只上传纹理）。
    pub thumbs: Vec<(String, ThumbImage)>,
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
    use crate::i18n::UiLang;
    let s = scheme.map(|c| c.label()).unwrap_or("?");
    let en = crate::i18n::ui_lang() == UiLang::En;
    // Product copy: do not surface raw GTK theme ids when they contradict the scheme
    // (e.g. prefer-light + Yaru-dark). Prefer human scheme only; theme only if aligned.
    let mismatch = match scheme {
        Some(ColorScheme::PreferLight) => theme.to_ascii_lowercase().contains("dark"),
        Some(ColorScheme::PreferDark) => !theme.is_empty() && !theme.to_ascii_lowercase().contains("dark"),
        _ => false,
    };
    if mismatch {
        if en {
            format!("Appearance: {s} (control theme pending sync)")
        } else {
            format!("外观：{s}（桌面控件主题待同步）")
        }
    } else if en {
        format!("Appearance: {s}")
    } else {
        format!("外观：{s}")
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
        Some(o) => Err(crate::i18n::tr(
            &format!("配色未变为 {}（当前 {}）", want.label(), o.label()),
            &format!(
                "Color scheme did not become {} (now {})",
                want.label(),
                o.label()
            ),
        )),
        None => Err(crate::i18n::tr(
            "无法读取 color-scheme（拒绝宣称成功）",
            "Cannot read color-scheme (refusing success)",
        )),
    }
}

/// F2: gsettings picture-uri 输出 → 绝对路径（'file:///x/y.png' → /x/y.png；纯函数）。
pub fn parse_picture_uri(stdout: &str) -> String {
    let t = stdout.trim().trim_matches('\'').trim_matches('"');
    t.strip_prefix("file://").unwrap_or(t).to_string()
}

// ---------------------------------------------------------------- 壁纸缩略图

/// 缩略图统一尺寸（16:9；卡面渲染 168×94 @2x 余量）。
pub const THUMB_W: u32 = 336;
pub const THUMB_H: u32 = 189;

/// 解码后的缩略图像素（UI 线程只负责上传纹理，不解码）。
/// PartialEq 走 Arc 指针语义：差分落槽零成本（内容同则同一 Arc）。
#[derive(Clone)]
pub struct ThumbImage {
    pub w: u32,
    pub h: u32,
    pub rgba: std::sync::Arc<[u8]>,
}

impl PartialEq for ThumbImage {
    fn eq(&self, other: &Self) -> bool {
        self.w == other.w && self.h == other.h && std::sync::Arc::ptr_eq(&self.rgba, &other.rgba)
    }
}
impl Eq for ThumbImage {}

impl std::fmt::Debug for ThumbImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ThumbImage({}x{}, {}B)", self.w, self.h, self.rgba.len())
    }
}

/// 缩略图缓存文件派生（纯函数）：路径+长度+mtime 哈希 → ~/.cache 下 png 名。
pub fn thumb_cache_path(cache_dir: &std::path::Path, src: &str, len: u64, mtime_secs: i64) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (src, len, mtime_secs).hash(&mut h);
    cache_dir.join(format!("{:016x}.png", h.finish()))
}

fn thumb_cache_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    let dir = home.join(".cache/agentos-settings/thumbs");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// 位图直用原路径；SVG 光栅化进缓存（优先 rsvg-convert：渐变/透明度渲染正确；
/// ImageMagick 内置 MSVG 对 url(#渐变) 引用渲染失败会出黑底，仅作回落）。
/// 指纹含渲染器标识——换渲染器旧缓存自动失效重铺。
fn ensure_thumb(src: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(src);
    let ext = p.extension()?.to_str()?.to_ascii_lowercase();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return Some(p.to_path_buf());
    }
    if ext != "svg" {
        return None;
    }
    let (renderer, raster_w) = if which("rsvg-convert").is_some() {
        ("rsvg", THUMB_W * 2)
    } else if which("convert").is_some() {
        ("im", THUMB_W * 2)
    } else {
        return None;
    };
    let meta = std::fs::metadata(p).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    // 渲染器纳入指纹：换渲染器旧缩略图自动失效
    let key = format!("{src}|{renderer}");
    let cache = thumb_cache_path(&thumb_cache_dir()?, &key, meta.len(), mtime);
    if cache.exists() {
        return Some(cache);
    }
    let out = cache.to_str()?;
    let ok = if renderer == "rsvg" {
        // 保比例出 2x 宽 PNG，cover-fit 由 decode_thumb 统一收尾
        run_cmd("rsvg-convert", &["-w", &raster_w.to_string(), src, "-o", out]).is_ok()
    } else {
        run_cmd(
            "convert",
            &[
                src,
                "-resize",
                &format!("{}x{}", raster_w, THUMB_H * 2),
                out,
            ],
        )
        .is_ok()
    };
    (ok && cache.exists()).then_some(cache)
}

/// 解码 PNG/JPG 为 RGBA8 并 cover-fit 到统一卡面（host/worker 线程调用，UI 零阻塞）。
fn decode_thumb(png_path: &std::path::Path) -> Option<ThumbImage> {
    use image::imageops::FilterType;
    let img = image::open(png_path).ok()?.to_rgba8();
    let (w0, h0) = (img.width() as f32, img.height() as f32);
    if w0 <= 0.0 || h0 <= 0.0 {
        return None;
    }
    let scale = (THUMB_W as f32 / w0).max(THUMB_H as f32 / h0);
    let (w1, h1) = (
        (w0 * scale).ceil().max(THUMB_W as f32) as u32,
        (h0 * scale).ceil().max(THUMB_H as f32) as u32,
    );
    let r = image::imageops::resize(&img, w1, h1, FilterType::Triangle);
    let (x, y) = ((w1 - THUMB_W) / 2, (h1 - THUMB_H) / 2);
    let c = image::imageops::crop_imm(&r, x, y, THUMB_W, THUMB_H).to_image();
    Some(ThumbImage {
        w: THUMB_W,
        h: THUMB_H,
        rgba: c.into_raw().into(),
    })
}

/// 进程级缩略图缓存（轮询保活不重解码；键=原壁纸路径）。
fn thumb_memo() -> &'static std::sync::Mutex<std::collections::HashMap<String, Option<ThumbImage>>> {
    static M: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Option<ThumbImage>>>,
    > = std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 批量取缩略图：命中进程缓存直接克隆 Arc；未命中 ensure+decode 后入缓存。
/// 失败（None）不入缓存——一次性环境抖动不得终身占位（下轮重试）。
pub fn load_thumbs(paths: &[String]) -> Vec<(String, ThumbImage)> {
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        let cached = thumb_memo().lock().ok().and_then(|m| m.get(p).cloned());
        let t = match cached {
            Some(t) => t,
            None => {
                let t = ensure_thumb(p).and_then(|f| decode_thumb(&f));
                if t.is_some() {
                    if let Ok(mut m) = thumb_memo().lock() {
                        m.insert(p.clone(), t.clone());
                    }
                }
                t
            }
        };
        if let Some(t) = t {
            out.push((p.clone(), t));
        }
    }
    out
}

/// F2: 壁纸人性化名（P3：禁裸文件名上桌；随进程 UI 语言）。
/// 已知产品图给双语言名，未知回落到去扩展名的文件名。
pub fn wallpaper_display_name(path: &str) -> String {
    use crate::i18n::UiLang;
    let stem = std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path);
    let en = crate::i18n::ui_lang() == UiLang::En;
    match stem {
        "agentos-default" => if en { "AgentOS Default" } else { "AgentOS 默认" }.into(),
        "agentos-light" => if en { "AgentOS Light" } else { "AgentOS 浅色" }.into(),
        "wallpaper" => if en { "AgentOS X Wallpaper" } else { "AgentOS X 壁纸" }.into(),
        "adwaita-l" => if en { "Adwaita (Light)" } else { "Adwaita（亮）" }.into(),
        "adwaita-d" => if en { "Adwaita (Dark)" } else { "Adwaita（暗）" }.into(),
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
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用，无法设置壁纸",
            "gsettings unavailable — cannot set wallpaper",
        )));
    }
    let uri = format!("file://{path}");
    for key in ["picture-uri", "picture-uri-dark"] {
        run_cmd_session(
            "gsettings",
            &["set", "org.gnome.desktop.background", key, &uri],
        )?;
    }
    // picture-options=none 时 GNOME 只画底色不画壁纸（宇机实证黑屏根因）——应用壁纸必须保 zoom
    run_cmd_session(
        "gsettings",
        &["set", "org.gnome.desktop.background", "picture-options", "zoom"],
    )?;
    let got = run_cmd(
        "gsettings",
        &["get", "org.gnome.desktop.background", "picture-uri"],
    )
    .unwrap_or_default();
    let observed = parse_picture_uri(&got);
    if observed != path {
        return Err(HostError::new(crate::i18n::tr(
            &format!("壁纸未生效（当前 {}）", wallpaper_display_name(&observed)),
            &format!(
                "Wallpaper did not apply (now {})",
                wallpaper_display_name(&observed)
            ),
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
                    thumbs: Vec::new(),
                    summary: appearance_summary(None, &t),
                });
            }
        }
        return Err(HostError::new(crate::i18n::tr(
            "外观后端不可用（无 gsettings）— 桌面 schema 未装或不在 GNOME 会话",
            "Appearance backend unavailable (no gsettings) — schema missing or not a GNOME session",
        )));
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
    let thumbs = load_thumbs(&wallpapers);
    Ok(AppearanceState {
        backend: "gsettings/org.gnome.desktop.interface".into(),
        color_scheme,
        gtk_theme: theme,
        wallpaper,
        wallpapers,
        thumbs,
        summary,
    })
}

pub fn set_color_scheme(scheme: ColorScheme) -> Result<(), HostError> {
    if which("gsettings").is_none() {
        return Err(HostError::new(crate::i18n::tr(
            "gsettings 不可用，无法设置配色",
            "gsettings unavailable — cannot set color scheme",
        )));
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
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        assert!(appearance_summary(Some(ColorScheme::PreferDark), "Adwaita").contains("深色"));
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let en_sum = appearance_summary(Some(ColorScheme::PreferDark), "Adwaita");
        assert!(en_sum.contains("Dark"), "en_sum={en_sum}");
        assert!(
            en_sum
                .chars()
                .all(|c| !('\u{4e00}'..='\u{9fff}').contains(&c)),
            "en appearance summary has CJK: {en_sum}"
        );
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
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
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
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/agentos/agentos-default.svg"),
            "AgentOS Default"
        );
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/agentos-x/wallpaper.png"),
            "AgentOS X Wallpaper"
        );
        assert_eq!(
            wallpaper_display_name("/usr/share/backgrounds/custom/my-photo.jpg"),
            "my-photo"
        );
    }

    #[test]
    fn thumb_cache_path_stable_and_sensitive() {
        let dir = std::path::Path::new("/tmp/x");
        let a = thumb_cache_path(dir, "/usr/share/backgrounds/a.svg", 100, 111);
        // 同参同名（缓存命中语义）
        assert_eq!(a, thumb_cache_path(dir, "/usr/share/backgrounds/a.svg", 100, 111));
        // mtime / 长度变化 → 失效重铺
        assert_ne!(a, thumb_cache_path(dir, "/usr/share/backgrounds/a.svg", 100, 112));
        assert_ne!(a, thumb_cache_path(dir, "/usr/share/backgrounds/a.svg", 101, 111));
        assert_ne!(a, thumb_cache_path(dir, "/usr/share/backgrounds/b.svg", 100, 111));
        assert!(a.extension().map(|e| e == "png").unwrap_or(false));
    }

    #[test]
    fn thumb_image_eq_is_pointer_semantics() {
        let buf: std::sync::Arc<[u8]> = vec![1u8, 2, 3, 4].into();
        let a = ThumbImage { w: 2, h: 1, rgba: buf.clone() };
        // 同 Arc 克隆相等（差分落槽零成本）
        assert_eq!(a, ThumbImage { w: 2, h: 1, rgba: buf });
        // 内容相同但不同 Arc 不等（换图必须触发纹理重传）
        let b = ThumbImage { w: 2, h: 1, rgba: vec![1u8, 2, 3, 4].into() };
        assert_ne!(a, b);
    }
}
