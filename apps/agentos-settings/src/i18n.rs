//! Product UI language for agentos-settings (zh_CN / en_US).
//! Settings chrome must follow session locale — never hard-pin Chinese only.

/// Product UI language (minimal: Chinese + English).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiLang {
    Zh,
    En,
}

/// Resolve UI language from locale / LANG-like strings (shipped pure).
///
/// Precedence: first non-empty tag that looks like a language id.
pub fn ui_lang_from_locale_tags(tags: &[&str]) -> UiLang {
    for raw in tags {
        let t = raw.trim().trim_matches('\'').to_ascii_lowercase();
        if t.is_empty() {
            continue;
        }
        // LANGUAGE=zh_CN:zh:en → take first segment
        let first = t.split(':').next().unwrap_or(&t);
        let base = first
            .split(|c| c == '.' || c == '@')
            .next()
            .unwrap_or(first);
        if base == "c" || base == "posix" {
            return UiLang::En;
        }
        if base.starts_with("zh") {
            return UiLang::Zh;
        }
        if base.starts_with("en") {
            return UiLang::En;
        }
        // other languages: fall through; last resort En for product minimal set
        if base.len() >= 2 {
            // Prefer En for non-zh until more locales ship
            return UiLang::En;
        }
    }
    UiLang::Zh
}

/// Session-facing resolver for Settings chrome.
///
/// Precedence: **session** LANGUAGE → LANG first (what the user logged into),
/// then system locale. System-first caused: user switched to English, re-logged,
/// shell LANG=en but Settings still Chinese because localectl lagged or hybrid.
pub fn ui_lang_from_session(system_locale: &str, lang_env: &str, language_env: &str) -> UiLang {
    ui_lang_from_locale_tags(&[language_env, lang_env, system_locale])
}

pub fn t_nav_group(lang: UiLang, group_key: &str) -> &'static str {
    match (lang, group_key) {
        (UiLang::Zh, "system") => "系统",
        (UiLang::En, "system") => "System",
        (UiLang::Zh, "devices") => "设备",
        (UiLang::En, "devices") => "Devices",
        (UiLang::Zh, "personal") => "个人",
        (UiLang::En, "personal") => "Personal",
        (UiLang::Zh, "lang_input") => "语言与输入",
        (UiLang::En, "lang_input") => "Language & input",
        (UiLang::Zh, "account") => "账户",
        (UiLang::En, "account") => "Accounts",
        _ => "",
    }
}

pub fn t_page_title(lang: UiLang, page_id: &str) -> &'static str {
    match (lang, page_id) {
        (UiLang::Zh, "system_update") => "系统更新",
        (UiLang::En, "system_update") => "System Update",
        (UiLang::Zh, "network") => "网络",
        (UiLang::En, "network") => "Network",
        (UiLang::Zh, "bluetooth") => "蓝牙",
        (UiLang::En, "bluetooth") => "Bluetooth",
        (UiLang::Zh, "display") => "显示",
        (UiLang::En, "display") => "Display",
        (UiLang::Zh, "sound") => "声音",
        (UiLang::En, "sound") => "Sound",
        (UiLang::Zh, "power") => "电源",
        (UiLang::En, "power") => "Power",
        (UiLang::Zh, "appearance") => "外观",
        (UiLang::En, "appearance") => "Appearance",
        (UiLang::Zh, "datetime") => "日期与时间",
        (UiLang::En, "datetime") => "Date & Time",
        (UiLang::Zh, "region") => "语言与区域",
        (UiLang::En, "region") => "Language & Region",
        (UiLang::Zh, "input_method") => "输入法",
        (UiLang::En, "input_method") => "Input Method",
        (UiLang::Zh, "keyboard_mouse") => "键盘与鼠标",
        (UiLang::En, "keyboard_mouse") => "Keyboard & Mouse",
        (UiLang::Zh, "users") => "用户",
        (UiLang::En, "users") => "Users",
        (UiLang::Zh, "about") => "关于",
        (UiLang::En, "about") => "About",
        _ => "",
    }
}

pub fn t_page_subtitle(lang: UiLang, page_id: &str) -> &'static str {
    match (lang, page_id) {
        (UiLang::Zh, "system_update") => "签名系统更新 · AgentOS OTA",
        (UiLang::En, "system_update") => "Signed system update · AgentOS OTA",
        (UiLang::Zh, "network") => "连接与无线网络",
        (UiLang::En, "network") => "Connections and Wi‑Fi",
        (UiLang::Zh, "bluetooth") => "适配器与设备",
        (UiLang::En, "bluetooth") => "Adapter and devices",
        (UiLang::Zh, "display") => "分辨率与输出",
        (UiLang::En, "display") => "Resolution and outputs",
        (UiLang::Zh, "sound") => "输出音量与静音",
        (UiLang::En, "sound") => "Volume and mute",
        (UiLang::Zh, "power") => "电池与休眠",
        (UiLang::En, "power") => "Battery and sleep",
        (UiLang::Zh, "appearance") => "浅色 / 深色外观",
        (UiLang::En, "appearance") => "Light / dark appearance",
        (UiLang::Zh, "datetime") => "时区与网络时间",
        (UiLang::En, "datetime") => "Time zone and network time",
        (UiLang::Zh, "region") => "系统语言 · 键盘布局 · 区域格式",
        (UiLang::En, "region") => "System language · keyboard · formats",
        (UiLang::Zh, "input_method") => "输入源与输入法引擎",
        (UiLang::En, "input_method") => "Input sources and engines",
        (UiLang::Zh, "keyboard_mouse") => "按键重复 · 指针 · 触控板",
        (UiLang::En, "keyboard_mouse") => "Key repeat · pointer · trackpad",
        (UiLang::Zh, "users") => "本机账户",
        (UiLang::En, "users") => "Local accounts",
        (UiLang::Zh, "about") => "系统标识与版本",
        (UiLang::En, "about") => "System identity and version",
        _ => "",
    }
}

/// Common chrome strings (buttons / brand / search).
pub fn t(lang: UiLang, key: &str) -> &'static str {
    match (lang, key) {
        (UiLang::Zh, "app_title") => "AgentOS 设置",
        (UiLang::En, "app_title") => "AgentOS Settings",
        (UiLang::Zh, "brand_sub") => "系统设置",
        (UiLang::En, "brand_sub") => "System Settings",
        (UiLang::Zh, "search_hint") => "搜索设置…",
        (UiLang::En, "search_hint") => "Search settings…",
        (UiLang::Zh, "refresh") => "刷新",
        (UiLang::En, "refresh") => "Refresh",
        (UiLang::Zh, "apply") => "应用",
        (UiLang::En, "apply") => "Apply",
        (UiLang::Zh, "open") => "打开",
        (UiLang::En, "open") => "Turn On",
        (UiLang::Zh, "close") => "关闭",
        (UiLang::En, "close") => "Turn Off",
        (UiLang::Zh, "on") => "已开启",
        (UiLang::En, "on") => "On",
        (UiLang::Zh, "off") => "已关闭",
        (UiLang::En, "off") => "Off",
        (UiLang::Zh, "scan_wifi") => "扫描 Wi‑Fi",
        (UiLang::En, "scan_wifi") => "Scan Wi‑Fi",
        (UiLang::Zh, "rescan") => "重新扫描",
        (UiLang::En, "rescan") => "Rescan",
        (UiLang::Zh, "connect") => "连接",
        (UiLang::En, "connect") => "Connect",
        (UiLang::Zh, "disconnect") => "断开",
        (UiLang::En, "disconnect") => "Disconnect",
        (UiLang::Zh, "related") => "相关设置",
        (UiLang::En, "related") => "Related",
        (UiLang::Zh, "footer") => "原生设置 · 签名 OTA",
        (UiLang::En, "footer") => "Native settings · signed OTA",
        (UiLang::Zh, "light") => "浅色",
        (UiLang::En, "light") => "Light",
        (UiLang::Zh, "dark") => "深色",
        (UiLang::En, "dark") => "Dark",
        (UiLang::Zh, "default") => "默认",
        (UiLang::En, "default") => "Default",
        (UiLang::Zh, "loading") => "加载中…",
        (UiLang::En, "loading") => "Loading…",
        (UiLang::Zh, "need_relogin") => "更改系统语言后，完整界面可能需要注销重新登录。",
        (UiLang::En, "need_relogin") => "Sign out and back in for the full interface language to apply.",
        (UiLang::Zh, "lang_applied_reopen") => "系统语言已写入（含顶栏会话配置）。设置界面已切换；右上角时钟/菜单需注销再登录后生效。",
        (UiLang::En, "lang_applied_reopen") => "Language saved for next session (top bar included). Settings UI switched now; sign out and back for the top-right bar.",
        (UiLang::Zh, "sys_version") => "系统版本",
        (UiLang::En, "sys_version") => "System version",
        (UiLang::Zh, "current_ver") => "当前版本",
        (UiLang::En, "current_ver") => "Current version",
        (UiLang::Zh, "target_ver") => "目标版本",
        (UiLang::En, "target_ver") => "Target version",
        (UiLang::Zh, "actions") => "操作",
        (UiLang::En, "actions") => "Actions",
        (UiLang::Zh, "check_update") => "检查更新",
        (UiLang::En, "check_update") => "Check for Updates",
        (UiLang::Zh, "apply_update") => "立即更新",
        (UiLang::En, "apply_update") => "Update Now",
        (UiLang::Zh, "ready") => "就绪",
        (UiLang::En, "ready") => "Ready",
        (UiLang::Zh, "update_available") => "有可用更新",
        (UiLang::En, "update_available") => "Update available",
        (UiLang::Zh, "up_to_date") => "已就绪",
        (UiLang::En, "up_to_date") => "Up to date",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tags_pick_zh_and_en() {
        assert_eq!(ui_lang_from_locale_tags(&["zh_CN.UTF-8"]), UiLang::Zh);
        assert_eq!(ui_lang_from_locale_tags(&["en_US.UTF-8"]), UiLang::En);
        assert_eq!(ui_lang_from_locale_tags(&["zh_CN:zh:en"]), UiLang::Zh);
        assert_eq!(ui_lang_from_locale_tags(&["en"]), UiLang::En);
        // LANGUAGE first → En even if process LANG is zh hybrid
        assert_eq!(
            ui_lang_from_session("en_US.UTF-8", "zh_CN.UTF-8", "en"),
            UiLang::En
        );
        // Session LANG preferred over system (user re-login with en env, system still zh)
        assert_eq!(
            ui_lang_from_session("zh_CN.UTF-8", "en_US.UTF-8", ""),
            UiLang::En
        );
        // System only when session empty
        assert_eq!(
            ui_lang_from_session("zh_CN.UTF-8", "", ""),
            UiLang::Zh
        );
    }

    #[test]
    fn titles_differ_for_zh_en() {
        assert_eq!(t_page_title(UiLang::Zh, "network"), "网络");
        assert_eq!(t_page_title(UiLang::En, "network"), "Network");
        assert_eq!(t_page_title(UiLang::Zh, "region"), "语言与区域");
        assert_eq!(t_page_title(UiLang::En, "region"), "Language & Region");
        assert_ne!(t(UiLang::Zh, "refresh"), t(UiLang::En, "refresh"));
        assert_eq!(t_nav_group(UiLang::En, "devices"), "Devices");
    }
}
