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
    if crate::i18n::ui_lang() == crate::i18n::UiLang::En {
        if layout.is_empty() {
            format!("Region: {loc}")
        } else {
            format!("Region: {loc} · Keyboard: {layout}")
        }
    } else if layout.is_empty() {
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
        return Err(HostError::new(crate::i18n::tr(
            "语言区域后端不可用（无 localectl 且 LANG 未设置）",
            "Locale backend unavailable (no localectl and LANG unset)",
        )));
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
        return Err(crate::i18n::tr(
            "无法读取系统 locale（拒绝宣称成功）",
            "Cannot read system locale (refusing success)",
        ));
    }
    if obs == want {
        Ok(())
    } else {
        Err(crate::i18n::tr(
            &format!("系统 locale 未变为 {want}（当前 {obs}）"),
            &format!("System locale did not become {want} (now {obs})"),
        ))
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
        Some(crate::i18n::tr(
            &format!(
                "系统语言已设为 {}，当前会话仍为 {} — 完整界面语言需注销后生效",
                locale_display_name(system),
                locale_display_name(env_lang)
            ),
            &format!(
                "System language is {}, this session is still {} — sign out for full UI language",
                locale_display_name(system),
                locale_display_name(env_lang)
            ),
        ))
    }
}

/// Product label for a locale id (follows UI language via `t_locale_name`).
pub fn locale_display_name(locale: &str) -> String {
    let lang = crate::i18n::ui_lang();
    let base = locale.split('.').next().unwrap_or(locale).trim();
    match base {
        "C" | "POSIX" => crate::i18n::tr("C（兼容）", "C (compatibility)"),
        _ => crate::i18n::t_locale_name(lang, locale),
    }
}

/// Product label for X11 / VC keyboard layout id.
pub fn layout_display_name(layout: &str) -> String {
    let first = layout.split(',').next().unwrap_or(layout).trim();
    let en = crate::i18n::ui_lang() == crate::i18n::UiLang::En;
    match (en, first) {
        (false, "cn") => "中文".into(),
        (true, "cn") => "Chinese".into(),
        (false, "us") => "英语（美国）".into(),
        (true, "us") => "English (US)".into(),
        (_, "jp") => "日本語".into(),
        (_, "kr") => "한국어".into(),
        (false, "gb") => "英语（英国）".into(),
        (true, "gb") => "English (UK)".into(),
        (_, "de") => "Deutsch".into(),
        (_, "fr") => "Français".into(),
        (_, "" | "(unset)") => crate::i18n::tr("未设置", "Unset"),
        (_, other) => other.to_string(),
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

/// Resolve desktop user's home for locale projection.
/// Prefer SUDO_USER / PKEXEC_UID user when Settings is elevated so we never
/// write language only into /root while agentx keeps an empty Languages=.
pub fn desktop_user_home() -> Option<std::path::PathBuf> {
    for key in ["SUDO_USER", "PKEXEC_UID"] {
        if key == "PKEXEC_UID" {
            if let Ok(uid) = std::env::var(key) {
                if let Ok(u) = uid.parse::<u32>() {
                    if let Some(home) = home_for_uid(u) {
                        return Some(home);
                    }
                }
            }
            continue;
        }
        if let Ok(user) = std::env::var(key) {
            if !user.is_empty() && user != "root" {
                if let Some(home) = home_for_user(&user) {
                    return Some(home);
                }
            }
        }
    }
    if let Ok(user) = std::env::var("USER") {
        if user != "root" {
            if let Some(home) = home_for_user(&user) {
                return Some(home);
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() && home != "/root" {
            return Some(std::path::PathBuf::from(home));
        }
    }
    // last resort: seat0 active user via loginctl
    if which("loginctl").is_some() {
        if let Ok(out) = run_cmd("loginctl", &["list-sessions", "--no-legend"]) {
            for line in out.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                // SESSION UID USER SEAT TTY ...
                if cols.len() >= 4 && cols[3] == "seat0" {
                    let user = cols[2];
                    if user != "gdm" && user != "root" {
                        if let Some(home) = home_for_user(user) {
                            return Some(home);
                        }
                    }
                }
            }
        }
    }
    None
}

fn home_for_user(user: &str) -> Option<std::path::PathBuf> {
    if which("getent").is_some() {
        if let Ok(out) = run_cmd("getent", &["passwd", user]) {
            let fields: Vec<&str> = out.trim().split(':').collect();
            if fields.len() >= 6 && !fields[5].is_empty() {
                return Some(std::path::PathBuf::from(fields[5]));
            }
        }
    }
    let p = std::path::PathBuf::from(format!("/home/{user}"));
    if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

fn home_for_uid(uid: u32) -> Option<std::path::PathBuf> {
    if which("getent").is_some() {
        if let Ok(out) = run_cmd("getent", &["passwd", &uid.to_string()]) {
            let fields: Vec<&str> = out.trim().split(':').collect();
            if fields.len() >= 6 && !fields[5].is_empty() {
                return Some(std::path::PathBuf::from(fields[5]));
            }
        }
    }
    None
}

fn desktop_username() -> Option<String> {
    for key in ["SUDO_USER", "USER"] {
        if let Ok(user) = std::env::var(key) {
            if !user.is_empty() && user != "root" {
                return Some(user);
            }
        }
    }
    if let Some(home) = desktop_user_home() {
        return home
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());
    }
    None
}

/// Write user session locale so GNOME shell / next login follow the switch.
/// Fixes hybrid mess: system en_US + environment.d zh + invalid LC_CTYPE=UTF-8.
pub fn write_user_locale_env(locale: &str) -> Result<(), HostError> {
    let home = desktop_user_home()
        .or_else(|| std::env::var("HOME").ok().map(std::path::PathBuf::from))
        .ok_or_else(|| HostError::new("无 HOME，无法写入用户语言"))?;
    let dir = home.join(".config/environment.d");
    std::fs::create_dir_all(&dir)
        .map_err(|e| HostError::new(format!("无法创建 environment.d：{e}")))?;
    let body = user_locale_env_body(locale);
    let path = dir.join("00-agentos-locale.conf");
    std::fs::write(&path, &body)
        .map_err(|e| HostError::new(format!("无法写入用户语言配置：{e}")))?;
    // If Settings ran elevated, env.d must still be owned by the desktop user
    // or agentos-desktop-session cannot read it on next login.
    if let Some(user) = desktop_username() {
        let _ = run_cmd("chown", &["-R", &format!("{user}:{user}"), &dir.to_string_lossy()]);
    }
    // Hard verify body on disk (refuse silent partial write).
    let read_back = std::fs::read_to_string(&path)
        .map_err(|e| HostError::new(format!("写入后无法读回 environment.d：{e}")))?;
    if !read_back.contains(&format!("LANG={locale}")) {
        return Err(HostError::new(format!(
            "environment.d 读回不含 LANG={locale}"
        )));
    }
    Ok(())
}

/// Pure AccountsService Language= / Languages= body patch (testable).
pub fn accounts_service_language_patch(existing: &str, locale: &str) -> String {
    let mut out = String::new();
    let mut saw_lang = false;
    let mut saw_langs = false;
    let mut in_user = false;
    for line in existing.lines() {
        let t = line.trim();
        if t == "[User]" {
            in_user = true;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if t.starts_with('[') && t != "[User]" {
            if in_user {
                if !saw_lang {
                    out.push_str(&format!("Language={locale}\n"));
                    saw_lang = true;
                }
                if !saw_langs {
                    out.push_str(&format!("Languages={locale};\n"));
                    saw_langs = true;
                }
            }
            in_user = false;
        }
        if in_user && t.starts_with("Language=") {
            out.push_str(&format!("Language={locale}\n"));
            saw_lang = true;
            continue;
        }
        if in_user && t.starts_with("Languages=") {
            out.push_str(&format!("Languages={locale};\n"));
            saw_langs = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if in_user {
        if !saw_lang {
            out.push_str(&format!("Language={locale}\n"));
        }
        if !saw_langs {
            out.push_str(&format!("Languages={locale};\n"));
        }
    }
    if !saw_lang && !existing.contains("[User]") {
        out.push_str(&format!("[User]\nLanguage={locale}\nLanguages={locale};\n"));
    }
    out
}

/// Write AccountsService Language so GDM/session top-bar language follows switch.
///
/// Prefer **Accounts D-Bus** (works as the logged-in user without root file
/// write). Direct `/var/lib/AccountsService/users/*` write is root-only and
/// was the reason language switch looked OK in Settings but re-login stayed zh.
pub fn write_accounts_service_language(locale: &str) -> Result<(), HostError> {
    let user = desktop_username().ok_or_else(|| {
        HostError::new("无法确定桌面用户，AccountsService 语言未写入")
    })?;
    // 1) D-Bus path (product path for non-root Settings)
    if which("busctl").is_some() {
        if let Ok(path_out) = run_cmd(
            "busctl",
            &[
                "--system",
                "call",
                "org.freedesktop.Accounts",
                "/org/freedesktop/Accounts",
                "org.freedesktop.Accounts",
                "FindUserByName",
                "s",
                &user,
            ],
        ) {
            // e.g. o "/org/freedesktop/Accounts/User1000"
            let obj = path_out
                .split_whitespace()
                .find(|t| t.starts_with("/org/freedesktop/Accounts/User"))
                .or_else(|| {
                    path_out
                        .split('"')
                        .find(|t| t.starts_with("/org/freedesktop/Accounts/User"))
                })
                .map(|s| s.trim_matches('"').to_string());
            if let Some(obj) = obj {
                let lang_ok = run_cmd(
                    "busctl",
                    &[
                        "--system",
                        "call",
                        "org.freedesktop.Accounts",
                        &obj,
                        "org.freedesktop.Accounts.User",
                        "SetLanguage",
                        "s",
                        locale,
                    ],
                )
                .is_ok();
                let _ = run_cmd(
                    "busctl",
                    &[
                        "--system",
                        "call",
                        "org.freedesktop.Accounts",
                        &obj,
                        "org.freedesktop.Accounts.User",
                        "SetFormatsLocale",
                        "s",
                        locale,
                    ],
                );
                if lang_ok {
                    return Ok(());
                }
            }
        }
    }
    // 2) File path (root/hot-deploy path)
    let path = std::path::PathBuf::from(format!("/var/lib/AccountsService/users/{user}"));
    let existing = if path.is_file() {
        std::fs::read_to_string(&path).unwrap_or_else(|_| "[User]\n".into())
    } else {
        "[User]\n".into()
    };
    let body = accounts_service_language_patch(&existing, locale);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, body) {
        Ok(()) => Ok(()),
        Err(e) => Err(HostError::new(format!(
            "无法写入 AccountsService 语言（D-Bus 与文件均失败）：{e}"
        ))),
    }
}

/// Set system + user locale so language actually follows the switch (store match).
/// Projects into: localectl LC_*, user environment.d, AccountsService Language,
/// and gsettings region — so next login top bar / Settings follow the choice.
///
/// The running gnome-shell top bar does **not** re-read LANG without a new
/// session. Callers should invoke [`request_session_relogin_for_locale`] after
/// success so the top-right clock/menus actually follow the switch (GDM
/// autologin brings the user back with the new pure LANGUAGE chain).
pub fn set_system_locale(locale: &str) -> Result<(), HostError> {
    if which("localectl").is_none() {
        return Err(HostError::new("localectl 不可用，无法设置系统区域"));
    }
    if locale.is_empty() || locale.contains(' ') {
        return Err(HostError::new("非法 locale"));
    }
    // Normalize to *.UTF-8 so LC_TIME / Accounts FormatsLocale never stay bare.
    let locale = normalize_locale_id(locale);
    let language = language_env_for_locale(&locale);
    // Full LC_* so clock / shell get valid categories (never bare LC_CTYPE=UTF-8).
    let mut args: Vec<String> = vec![
        "set-locale".into(),
        format!("LANG={locale}"),
        format!("LC_MESSAGES={locale}"),
        format!("LC_TIME={locale}"),
        format!("LC_CTYPE={locale}"),
        format!("LC_NUMERIC={locale}"),
        format!("LC_MONETARY={locale}"),
    ];
    if !language.is_empty() {
        args.push(format!("LANGUAGE={language}"));
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let _ = run_cmd("localectl", &arg_refs)?;
    // Full locale.conf (not LANG-only): a partial write leaves LANGUAGE=zh while
    // LANG=en and re-login Settings stays Chinese / hybrid top bar.
    let conf_body = format!(
        "LANG={locale}\nLANGUAGE={language}\nLC_MESSAGES={locale}\nLC_TIME={locale}\nLC_CTYPE={locale}\nLC_NUMERIC={locale}\nLC_MONETARY={locale}\n"
    );
    let _ = std::fs::write("/etc/locale.conf", &conf_body);
    // Ubuntu also reads /etc/default/locale
    let _ = std::fs::write("/etc/default/locale", &conf_body);
    // User session projection — hard fail if cannot write (was silently dropped).
    write_user_locale_env(&locale)?;
    // GDM / AccountsService — empty Languages= left top bar / greeter language stuck.
    write_accounts_service_language(&locale)?;
    // Drop legacy pam_environment locale overrides that fight environment.d.
    clear_pam_environment_locale_overrides();
    // GNOME region (formats / calendar) on live user session bus when possible.
    apply_gsettings_region(&locale);
    // Align this process so Settings chrome matches without waiting for re-login.
    std::env::set_var("LANG", &locale);
    if !language.is_empty() {
        std::env::set_var("LANGUAGE", &language);
    }
    for key in ["LC_MESSAGES", "LC_TIME", "LC_CTYPE", "LC_NUMERIC", "LC_MONETARY"] {
        std::env::set_var(key, &locale);
    }
    let mut last = String::new();
    for _ in 0..10 {
        match probe_locale() {
            Ok(st) => {
                last = st.system_locale.clone();
                if verify_system_locale(&locale, &st.system_locale).is_ok() {
                    // Verify user env.d
                    if let Some(home) = desktop_user_home() {
                        let conf = home.join(".config/environment.d/00-agentos-locale.conf");
                        if conf.is_file() {
                            if let Ok(body) = std::fs::read_to_string(&conf) {
                                if !body.contains(&format!("LANG={locale}")) {
                                    return Err(HostError::new(
                                        "用户 environment.d 语言文件未写入正确 LANG",
                                    ));
                                }
                            }
                        } else {
                            return Err(HostError::new(
                                "用户 environment.d 语言文件不存在",
                            ));
                        }
                    }
                    // Verify AccountsService Language matches (GDM re-login source).
                    // Accept base match: en_US.UTF-8 ↔ en_US / zh_CN.UTF-8 ↔ zh_CN
                    if let Err(e) = verify_accounts_language(&locale) {
                        return Err(e);
                    }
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

/// Accounts Language must match the chosen locale base or re-login stays on the old language.
fn verify_accounts_language(locale: &str) -> Result<(), HostError> {
    let Some(user) = desktop_username() else {
        return Ok(()); // cannot check; write path already tried
    };
    if which("busctl").is_none() {
        return Ok(());
    }
    let path_out = run_cmd(
        "busctl",
        &[
            "--system",
            "call",
            "org.freedesktop.Accounts",
            "/org/freedesktop/Accounts",
            "org.freedesktop.Accounts",
            "FindUserByName",
            "s",
            &user,
        ],
    )
    .unwrap_or_default();
    let obj = path_out
        .split_whitespace()
        .find(|t| t.starts_with("/org/freedesktop/Accounts/User"))
        .or_else(|| {
            path_out
                .split('"')
                .find(|t| t.starts_with("/org/freedesktop/Accounts/User"))
        })
        .map(|s| s.trim_matches('"').to_string());
    let Some(obj) = obj else {
        return Err(HostError::new(
            "AccountsService 用户路径未找到 — 语言切换后登录仍可能用旧语言",
        ));
    };
    let prop = run_cmd(
        "busctl",
        &[
            "--system",
            "get-property",
            "org.freedesktop.Accounts",
            &obj,
            "org.freedesktop.Accounts.User",
            "Language",
        ],
    )
    .unwrap_or_default();
    // e.g. s "en_US" or s "zh_CN.UTF-8"
    let base = locale.split('.').next().unwrap_or(locale);
    let prop_l = prop.to_ascii_lowercase();
    let base_l = base.to_ascii_lowercase();
    if prop_l.contains(&base_l) || prop_l.contains(&locale.to_ascii_lowercase()) {
        return Ok(());
    }
    Err(HostError::new(format!(
        "AccountsService Language 未变为 {locale}（读回 {prop}）— 重登会仍用旧语言，拒绝宣称成功"
    )))
}

/// Ensure locale ids used for LANG/LC_* end with `.UTF-8`.
pub fn normalize_locale_id(locale: &str) -> String {
    let t = locale.trim();
    if t.is_empty() {
        return t.to_string();
    }
    if t.contains('.') {
        // en_US.utf8 → en_US.UTF-8
        if let Some((base, _cs)) = t.split_once('.') {
            return format!("{base}.UTF-8");
        }
        return t.to_string();
    }
    format!("{t}.UTF-8")
}

/// Schedule a soft logout so the next session picks up language for the top bar.
///
/// GNOME Shell inherits LANG at session start; rewriting environment.d alone
/// cannot flip the running top-right clock. On AgentOS Desktop with GDM
/// autologin, logout returns the user automatically with the pure chain from
/// `agentos-desktop-session` + environment.d.
pub fn request_session_relogin_for_locale() {
    // Prefer gnome-session-quit (session-aware). Fall back to loginctl.
    // Delay long enough for localectl + environment.d + Accounts to flush
    // before the session dies — premature logout left re-login on old zh.
    //
    // 宇 2026-08-01：PostSession 会把 AutomaticLogin 翻成 TimedLogin 画 greeter；
    // 若 greeter 卡死用户看到「黑屏」。先落盘兜底标记 + 尽量保证 conf 可恢复。
    if which("gnome-session-quit").is_some() {
        let _ = std::process::Command::new("sh")
            .args([
                "-c",
                "sleep 2.5; \
                 sync; \
                 touch /run/agentos-restore-autologin.pending 2>/dev/null || true; \
                 gnome-session-quit --logout --no-prompt 2>/dev/null \
                 || loginctl terminate-session \"${XDG_SESSION_ID:-}\" 2>/dev/null \
                 || true",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        return;
    }
    if let Ok(sid) = std::env::var("XDG_SESSION_ID") {
        if !sid.is_empty() && which("loginctl").is_some() {
            let _ = std::process::Command::new("sh")
                .args([
                    "-c",
                    &format!(
                        "sleep 2.5; sync; loginctl terminate-session {sid} 2>/dev/null || true"
                    ),
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    }
}

/// Remove conflicting LANG/LC_* from ~/.pam_environment entirely.
///
/// pam_env `DEFAULT=` lines **override** environment.d and caused hybrid:
/// system/session zh while pam forced en (or the reverse). Settings language
/// switch looked OK then re-login still Chinese. Do not rewrite DEFAULT= — delete.
fn clear_pam_environment_locale_overrides() {
    let Some(home) = desktop_user_home() else {
        return;
    };
    let path = home.join(".pam_environment");
    if !path.is_file() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    let mut kept = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        // Match LANG / LANGUAGE / LC_* even with " DEFAULT=" pam syntax
        let key = t.split_whitespace().next().unwrap_or("");
        let upper = key.to_ascii_uppercase();
        if upper == "LANG"
            || upper == "LANGUAGE"
            || upper.starts_with("LC_")
            || upper.starts_with("LANG=")
            || upper.starts_with("LANGUAGE=")
            || upper.starts_with("LC_")
        {
            continue;
        }
        // Also drop "LANG DEFAULT=..." form
        if upper.starts_with("LANG") || upper.starts_with("LANGUAGE") || upper.starts_with("LC_") {
            continue;
        }
        if !t.is_empty() {
            kept.push(line.to_string());
        }
    }
    if kept.is_empty() {
        let _ = std::fs::remove_file(&path);
    } else {
        let _ = std::fs::write(&path, kept.join("\n") + "\n");
    }
}

fn apply_gsettings_region(locale: &str) {
    if which("gsettings").is_none() {
        return;
    }
    let _ = run_cmd(
        "gsettings",
        &["set", "org.gnome.system.locale", "region", locale],
    );
    let Some(user) = desktop_username() else {
        return;
    };
    // Prefer live session bus (not a throwaway dbus-run-session) so dconf sticks.
    if let Ok(uid) = run_cmd("id", &["-u", &user]) {
        let uid = uid.trim();
        let bus = format!("unix:path=/run/user/{uid}/bus");
        if std::path::Path::new(&format!("/run/user/{uid}/bus")).exists() && which("sudo").is_some()
        {
            let _ = run_cmd(
                "sudo",
                &[
                    "-u",
                    &user,
                    "env",
                    &format!("DBUS_SESSION_BUS_ADDRESS={bus}"),
                    "gsettings",
                    "set",
                    "org.gnome.system.locale",
                    "region",
                    locale,
                ],
            );
            return;
        }
    }
    if which("sudo").is_some() {
        let _ = run_cmd(
            "sudo",
            &[
                "-u",
                &user,
                "dbus-run-session",
                "--",
                "gsettings",
                "set",
                "org.gnome.system.locale",
                "region",
                locale,
            ],
        );
    }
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
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let note = locale_session_note("zh_CN.UTF-8", "en_US.UTF-8").expect("note");
        assert!(note.contains("注销"));
        assert!(note.contains("简体中文"));
        assert!(locale_session_note("zh_CN.UTF-8", "zh_CN.UTF-8").is_none());
        assert_eq!(locale_display_name("zh_CN.UTF-8"), "简体中文");
        assert_eq!(layout_display_name("cn"), "中文");
        assert_eq!(layout_display_name("(unset)"), "未设置");
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let note_en = locale_session_note("zh_CN.UTF-8", "en_US.UTF-8").expect("note en");
        assert!(note_en.contains("sign out") || note_en.contains("System language"));
        assert_eq!(locale_display_name("zh_CN.UTF-8"), "Simplified Chinese");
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

    #[test]
    fn accounts_service_language_fills_empty_languages() {
        // Live bug: Languages=; left top-bar language unpinned after re-login.
        let existing = "[User]\nLanguages=;\nSession=agentos-x\n";
        let patched = accounts_service_language_patch(existing, "en_US.UTF-8");
        assert!(patched.contains("Language=en_US.UTF-8"));
        assert!(patched.contains("Languages=en_US.UTF-8;"));
        assert!(!patched.contains("Languages=;\n"));
        let zh = accounts_service_language_patch(&patched, "zh_CN.UTF-8");
        assert!(zh.contains("Language=zh_CN.UTF-8"));
        assert!(zh.contains("Languages=zh_CN.UTF-8;"));
    }
}
