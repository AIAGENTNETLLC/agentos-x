//! Product UI language for agentos-settings (zh_CN / en_US).
//! Settings chrome must follow session locale — never hard-pin Chinese only.

/// Product UI language (minimal: Chinese + English).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiLang {
    Zh,
    En,
}

/// 进程级 UI 语言单元（gettext 式环境量）：host 层 summary/壁纸名构建时读取，
/// 避免语言参数层层穿透污染 host 签名。UI 线程在语言解析/切换时写入；
/// 轮询 worker 下一次探测即跟随（≤10s 收敛）。
static UI_LANG: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_ui_lang(lang: UiLang) {
    UI_LANG.store(
        match lang {
            UiLang::Zh => 0,
            UiLang::En => 1,
        },
        std::sync::atomic::Ordering::Relaxed,
    );
    UI_LANG_SET.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// True after `set_ui_lang` from Settings main / language apply.
static UI_LANG_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn ui_lang() -> UiLang {
    // Host workers may run before first paint: bootstrap from process env once.
    if !UI_LANG_SET.load(std::sync::atomic::Ordering::Relaxed) {
        let language = std::env::var("LANGUAGE").unwrap_or_default();
        let lang = std::env::var("LANG").unwrap_or_default();
        let boot = ui_lang_from_locale_tags(&[&language, &lang]);
        set_ui_lang(boot);
    }
    match UI_LANG.load(std::sync::atomic::Ordering::Relaxed) {
        1 => UiLang::En,
        _ => UiLang::Zh,
    }
}

/// Bilingual runtime string (host status / errors shown in the UI body).
#[inline]
pub fn tr(zh: &str, en: &str) -> String {
    match ui_lang() {
        UiLang::En => en.to_string(),
        UiLang::Zh => zh.to_string(),
    }
}

/// Bilingual `&'static str` for simple labels.
#[inline]
pub fn trs(zh: &'static str, en: &'static str) -> &'static str {
    match ui_lang() {
        UiLang::En => en,
        UiLang::Zh => zh,
    }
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

#[cfg(test)]
mod detect_hybrid_tests {
    use super::*;

    #[test]
    fn session_language_en_wins_over_system_zh() {
        // Pure EN session after successful switch
        assert_eq!(
            ui_lang_from_session("zh_CN.UTF-8", "en_US.UTF-8", "en"),
            UiLang::En
        );
    }

    #[test]
    fn session_zh_wins_when_env_intent_is_en() {
        // Live shell is zh — Settings must not flip EN from stale env.d intent
        assert_eq!(
            ui_lang_from_session("zh_CN.UTF-8", "zh_CN.UTF-8", "zh_CN:zh:en"),
            UiLang::Zh
        );
    }

    #[test]
    fn empty_session_falls_to_system() {
        assert_eq!(ui_lang_from_session("en_US.UTF-8", "", ""), UiLang::En);
        assert_eq!(ui_lang_from_session("zh_CN.UTF-8", "", ""), UiLang::Zh);
    }
}

pub fn t_nav_group(lang: UiLang, group_key: &str) -> &'static str {
    match (lang, group_key) {
        (UiLang::Zh, "system") => "系统",
        (UiLang::En, "system") => "System",
        (UiLang::Zh, "network") => "网络与连接",
        (UiLang::En, "network") => "Network & connections",
        (UiLang::Zh, "devices") => "设备",
        (UiLang::En, "devices") => "Devices",
        (UiLang::Zh, "personal") => "个人",
        (UiLang::En, "personal") => "Personal",
        (UiLang::Zh, "lang_time") => "语言与时间",
        (UiLang::En, "lang_time") => "Language & time",
        (UiLang::Zh, "account") => "账户与安全",
        (UiLang::En, "account") => "Account & security",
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
        (UiLang::Zh, "overview") => "系统总览",
        (UiLang::En, "overview") => "Overview",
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
        (UiLang::Zh, "overview") => "设备、硬件与系统版本",
        (UiLang::En, "overview") => "Device, hardware and system version",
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
        (UiLang::Zh, "loading_status") => "正在读取系统状态…",
        (UiLang::En, "loading_status") => "Reading system status…",
        (UiLang::Zh, "service_unavailable") => "无法连接系统服务",
        (UiLang::En, "service_unavailable") => "Cannot reach system service",
        (UiLang::Zh, "service_unavailable_hint") => "这是真实后端探测结果，不是占位页。后台正在自动重试。",
        (UiLang::En, "service_unavailable_hint") => "This is a real backend probe result, not a stub. Retrying automatically in the background.",
        (UiLang::Zh, "not_applied") => "未生效",
        (UiLang::En, "not_applied") => "Not applied",
        (UiLang::Zh, "need_relogin") => "更改系统语言后，右上角时钟/菜单需重新登录才会跟随。",
        (UiLang::En, "need_relogin") => "The top-right clock/menus need a new login to follow the language.",
        (UiLang::Zh, "lang_applied_reopen") => "系统语言已写入。即将自动注销以更新右上角时钟与菜单（自动登录会回到桌面）。",
        (UiLang::En, "lang_applied_reopen") => "Language saved. Signing out now so the top-right clock and menus follow (autologin will return you to the desktop).",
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
        // Region page body
        (UiLang::Zh, "region_section") => "语言与区域",
        (UiLang::En, "region_section") => "Language & Region",
        (UiLang::Zh, "system_language") => "系统语言",
        (UiLang::En, "system_language") => "System language",
        (UiLang::Zh, "current_session") => "当前会话",
        (UiLang::En, "current_session") => "Current session",
        (UiLang::Zh, "keyboard_layout") => "键盘布局",
        (UiLang::En, "keyboard_layout") => "Keyboard layout",
        (UiLang::Zh, "unset") => "未设置",
        (UiLang::En, "unset") => "Unset",
        (UiLang::Zh, "other_locale_code") => "其他语言代码",
        (UiLang::En, "other_locale_code") => "Other locale code",
        (UiLang::Zh, "locale_advanced_hint") => "高级选项。通常需要管理员权限；失败会显示未生效。",
        (UiLang::En, "locale_advanced_hint") => "Advanced. Usually needs admin rights; failures show as not applied.",
        (UiLang::Zh, "lang_zh_cn") => "简体中文",
        (UiLang::En, "lang_zh_cn") => "Simplified Chinese",
        (UiLang::Zh, "lang_zh_tw") => "繁体中文",
        (UiLang::En, "lang_zh_tw") => "Traditional Chinese",
        (UiLang::Zh, "lang_en_us") => "英语（美国）",
        (UiLang::En, "lang_en_us") => "English (US)",
        (UiLang::Zh, "lang_en_gb") => "英语（英国）",
        (UiLang::En, "lang_en_gb") => "English (UK)",
        (UiLang::Zh, "layout_cn") => "中文",
        (UiLang::En, "layout_cn") => "Chinese",
        (UiLang::Zh, "layout_us") => "英语（美国）",
        (UiLang::En, "layout_us") => "English (US)",
        // Network page body
        (UiLang::Zh, "net_status") => "网络状态",
        (UiLang::En, "net_status") => "Network status",
        (UiLang::Zh, "wifi_row") => "Wi‑Fi",
        (UiLang::En, "wifi_row") => "Wi‑Fi",
        (UiLang::Zh, "wifi_hint") => "打开后可扫描并连接无线网络",
        (UiLang::En, "wifi_hint") => "Turn on to scan and join wireless networks",
        (UiLang::Zh, "net_master") => "网络总开关",
        (UiLang::En, "net_master") => "Networking",
        (UiLang::Zh, "net_master_hint") => "关闭后将断开全部网络连接",
        (UiLang::En, "net_master_hint") => "Turns off all network interfaces",
        (UiLang::Zh, "net_devices") => "网络设备",
        (UiLang::En, "net_devices") => "Network devices",
        (UiLang::Zh, "saved_connections") => "已保存连接",
        (UiLang::En, "saved_connections") => "Saved connections",
        (UiLang::Zh, "nearby_wifi") => "附近 Wi‑Fi",
        (UiLang::En, "nearby_wifi") => "Nearby Wi‑Fi",
        (UiLang::Zh, "wireless") => "无线",
        (UiLang::En, "wireless") => "Wi‑Fi",
        (UiLang::Zh, "wired") => "有线",
        (UiLang::En, "wired") => "Wired",
        (UiLang::Zh, "loopback") => "回环",
        (UiLang::En, "loopback") => "Loopback",
        (UiLang::Zh, "connected") => "已连接",
        (UiLang::En, "connected") => "Connected",
        (UiLang::Zh, "disconnected") => "未连接",
        (UiLang::En, "disconnected") => "Disconnected",
        (UiLang::Zh, "inactive") => "未激活",
        (UiLang::En, "inactive") => "Inactive",
        (UiLang::Zh, "no_saved_nets") => "暂无已保存的网络连接",
        (UiLang::En, "no_saved_nets") => "No saved connections",
        (UiLang::Zh, "wifi_scan_ok") => "已扫描附近无线网络",
        (UiLang::En, "wifi_scan_ok") => "Scanned nearby wireless networks",
        (UiLang::Zh, "wifi_reading") => "正在读取无线网络列表…",
        (UiLang::En, "wifi_reading") => "Reading wireless networks…",
        (UiLang::Zh, "wifi_empty") => "未发现接入点。若接口显示「未就绪」，请稍后重试扫描。",
        (UiLang::En, "wifi_empty") => "No access points. If the adapter is not ready, wait and rescan.",
        (UiLang::Zh, "in_use") => "使用中",
        (UiLang::En, "in_use") => "In use",
        // Date & time
        (UiLang::Zh, "datetime_section") => "日期与时间",
        (UiLang::En, "datetime_section") => "Date & time",
        (UiLang::Zh, "local_time") => "本地时间",
        (UiLang::En, "local_time") => "Local time",
        (UiLang::Zh, "utc_time") => "世界时",
        (UiLang::En, "utc_time") => "Universal time",
        (UiLang::Zh, "timezone") => "时区",
        (UiLang::En, "timezone") => "Time zone",
        (UiLang::Zh, "auto_time") => "自动设置时间",
        (UiLang::En, "auto_time") => "Set time automatically",
        (UiLang::Zh, "auto_time_hint") => "通过网络同步时间（推荐开启）",
        (UiLang::En, "auto_time_hint") => "Sync time from the network (recommended)",
        (UiLang::Zh, "common_tz") => "常用时区",
        (UiLang::En, "common_tz") => "Common time zones",
        (UiLang::Zh, "custom_tz") => "自定义时区",
        (UiLang::En, "custom_tz") => "Custom time zone",
        (UiLang::Zh, "tz_hint") => "可填写标准时区名（如 Asia/Shanghai）。失败时会提示未生效。",
        (UiLang::En, "tz_hint") => "Use a standard zone name (e.g. Asia/Shanghai). Failures show as not applied.",
        (UiLang::Zh, "tz_set_ok") => "时区已设为",
        (UiLang::En, "tz_set_ok") => "Time zone set to",
        (UiLang::Zh, "ntp_on_ok") => "已开启自动对时",
        (UiLang::En, "ntp_on_ok") => "Automatic time sync on",
        (UiLang::Zh, "ntp_off_ok") => "已关闭自动对时",
        (UiLang::En, "ntp_off_ok") => "Automatic time sync off",
        // Appearance / Bluetooth / Display / Sound / Power (high-traffic)
        (UiLang::Zh, "appearance_section") => "外观",
        (UiLang::En, "appearance_section") => "Appearance",
        (UiLang::Zh, "appearance_mode") => "外观模式",
        (UiLang::En, "appearance_mode") => "Appearance mode",
        (UiLang::Zh, "appearance_hint") => "浅色 / 深色会同步桌面控件主题；未生效时会显示错误。",
        (UiLang::En, "appearance_hint") => "Light / dark follows desktop chrome; errors show if not applied.",
        (UiLang::Zh, "appearance_switched") => "外观已切换为",
        (UiLang::En, "appearance_switched") => "Appearance set to",
        (UiLang::Zh, "wallpaper_section") => "壁纸",
        (UiLang::En, "wallpaper_section") => "Wallpaper",
        (UiLang::Zh, "wallpaper_hint") => "点击即应用到桌面；浅色与深色模式共用同一壁纸。",
        (UiLang::En, "wallpaper_hint") => "Click to apply; shared by light and dark modes.",
        (UiLang::Zh, "wallpaper_set") => "壁纸已更换",
        (UiLang::En, "wallpaper_set") => "Wallpaper applied",
        (UiLang::Zh, "wallpaper_none") => "未找到系统壁纸",
        (UiLang::En, "wallpaper_none") => "No system wallpapers found",
        (UiLang::Zh, "bluetooth_section") => "蓝牙",
        (UiLang::En, "bluetooth_section") => "Bluetooth",
        (UiLang::Zh, "backend") => "后端",
        (UiLang::En, "backend") => "Backend",
        (UiLang::Zh, "bt_power") => "蓝牙电源",
        (UiLang::En, "bt_power") => "Bluetooth power",
        (UiLang::Zh, "bt_power_hint") => "BlueZ / rfkill 适配器开关",
        (UiLang::En, "bt_power_hint") => "BlueZ / rfkill adapter power",
        (UiLang::Zh, "bt_paired") => "已配对设备",
        (UiLang::En, "bt_paired") => "Paired devices",
        (UiLang::Zh, "bt_none") => "暂无设备 · 打开蓝牙后可在此查看配对列表",
        (UiLang::En, "bt_none") => "No devices yet · turn on Bluetooth to list pairs",
        (UiLang::Zh, "paired") => "已配对",
        (UiLang::En, "paired") => "Paired",
        (UiLang::Zh, "display_section") => "显示",
        (UiLang::En, "display_section") => "Display",
        (UiLang::Zh, "next_resolution") => "切换下一分辨率",
        (UiLang::En, "next_resolution") => "Next resolution",
        (UiLang::Zh, "display_hint") => "作用于主显示器 · 在可用模式列表中循环",
        (UiLang::En, "display_hint") => "Primary display · cycles available modes",
        (UiLang::Zh, "primary_display") => "主屏",
        (UiLang::En, "primary_display") => "Primary",
        (UiLang::Zh, "current_mode") => "当前模式",
        (UiLang::En, "current_mode") => "Current mode",
        (UiLang::Zh, "sound_out") => "声音输出",
        (UiLang::En, "sound_out") => "Sound output",
        (UiLang::Zh, "playing") => "播放中",
        (UiLang::En, "playing") => "Playing",
        (UiLang::Zh, "muted") => "静音",
        (UiLang::En, "muted") => "Muted",
        (UiLang::Zh, "unmute") => "取消静音",
        (UiLang::En, "unmute") => "Unmute",
        (UiLang::Zh, "volume") => "音量",
        (UiLang::En, "volume") => "Volume",
        (UiLang::Zh, "output_device") => "输出设备",
        (UiLang::En, "output_device") => "Output device",
        (UiLang::Zh, "quick_volume") => "快速音量",
        (UiLang::En, "quick_volume") => "Quick volume",
        (UiLang::Zh, "power_section") => "电源",
        (UiLang::En, "power_section") => "Power",
        (UiLang::Zh, "power_actions") => "电源操作",
        (UiLang::En, "power_actions") => "Power actions",
        (UiLang::Zh, "status") => "状态",
        (UiLang::En, "status") => "Status",
        (UiLang::Zh, "battery") => "电池",
        (UiLang::En, "battery") => "Battery",
        (UiLang::Zh, "ac_power") => "交流电",
        (UiLang::En, "ac_power") => "AC",
        (UiLang::Zh, "refresh_battery") => "刷新电量",
        (UiLang::En, "refresh_battery") => "Refresh battery",
        (UiLang::Zh, "suspend_now") => "立即休眠",
        (UiLang::En, "suspend_now") => "Suspend now",
        (UiLang::Zh, "no_match") => "无匹配项",
        (UiLang::En, "no_match") => "No matches",
        (UiLang::Zh, "release_notes") => "发行说明",
        (UiLang::En, "release_notes") => "Release notes",
        (UiLang::Zh, "ota_backend_note") => "由 agentos-updated 执行签名 OTA · 不走 apt / Ubuntu 软件更新",
        (UiLang::En, "ota_backend_note") => "Signed OTA via agentos-updated · not apt / Ubuntu Software Updater",
        // About
        (UiLang::Zh, "about_tagline") => "自己的系统 · 自己的升级 · 自己的设置",
        (UiLang::En, "about_tagline") => "Our system · our upgrades · our settings",
        (UiLang::Zh, "hostname") => "主机名",
        (UiLang::En, "hostname") => "Hostname",
        (UiLang::Zh, "kernel") => "内核",
        (UiLang::En, "kernel") => "Kernel",
        (UiLang::Zh, "about_settings_note") => "产品设置入口为自研 AgentOS Settings · 不再改造 GNOME/Ubuntu 控制中心",
        (UiLang::En, "about_settings_note") => "Product settings are AgentOS Settings — not a reskin of GNOME/Ubuntu Control Center",
        (UiLang::Zh, "about_brand_note") => "品牌主色 #3DF59A · 画布 #0C0B0A · AgentNet Brand System",
        (UiLang::En, "about_brand_note") => "Brand accent #3DF59A · canvas #0C0B0A · AgentNet Brand System",
        // Overview page (M1 IA 2.0)
        (UiLang::Zh, "ov_device_section") => "设备",
        (UiLang::En, "ov_device_section") => "Device",
        (UiLang::Zh, "ov_hw_section") => "硬件",
        (UiLang::En, "ov_hw_section") => "Hardware",
        (UiLang::Zh, "ov_processor") => "处理器",
        (UiLang::En, "ov_processor") => "Processor",
        (UiLang::Zh, "ov_memory") => "内存",
        (UiLang::En, "ov_memory") => "Memory",
        (UiLang::Zh, "ov_disk") => "磁盘",
        (UiLang::En, "ov_disk") => "Storage",
        (UiLang::Zh, "ov_graphics") => "显卡",
        (UiLang::En, "ov_graphics") => "Graphics",
        (UiLang::Zh, "ov_cores_suffix") => " 核",
        (UiLang::En, "ov_cores_suffix") => " cores",
        (UiLang::Zh, "ov_unknown") => "未知",
        (UiLang::En, "ov_unknown") => "Unknown",
        (UiLang::Zh, "ov_update_entry") => "软件更新",
        (UiLang::En, "ov_update_entry") => "Software Update",
        (UiLang::Zh, "ov_update_hint") => "检查并安装签名系统更新",
        (UiLang::En, "ov_update_hint") => "Check for and install signed system updates",
        // ---- M2：人性化名（P3 裸技术字符串治理，host 层出 key，UI 翻译）----
        (UiLang::Zh, "sink_default") => "默认输出",
        (UiLang::En, "sink_default") => "Default Output",
        (UiLang::Zh, "sink_bluetooth") => "蓝牙音频设备",
        (UiLang::En, "sink_bluetooth") => "Bluetooth Audio",
        (UiLang::Zh, "sink_usb") => "USB 音频设备",
        (UiLang::En, "sink_usb") => "USB Audio Device",
        (UiLang::Zh, "sink_builtin") => "内置扬声器",
        (UiLang::En, "sink_builtin") => "Built-in Speakers",
        (UiLang::Zh, "sink_unknown") => "音频输出设备",
        (UiLang::En, "sink_unknown") => "Audio Output",
        (UiLang::Zh, "out_internal") => "内置显示器",
        (UiLang::En, "out_internal") => "Built-in Display",
        (UiLang::Zh, "out_external") => "外接显示器",
        (UiLang::En, "out_external") => "External Display",
        (UiLang::Zh, "out_unknown") => "显示器",
        (UiLang::En, "out_unknown") => "Display",
        // ---- M2 P4-a：网络页头短状态（长 summary 移副题行）----
        (UiLang::Zh, "net_pill_disabled") => "网络已关闭",
        (UiLang::En, "net_pill_disabled") => "Network Off",
        (UiLang::Zh, "net_pill_online") => "已连接",
        (UiLang::En, "net_pill_online") => "Connected",
        (UiLang::Zh, "net_pill_offline") => "未连接",
        (UiLang::En, "net_pill_offline") => "Not Connected",
        // ---- M2：蓝牙空态 / 显示行 ----
        (UiLang::Zh, "bt_empty_title") => "没有已配对的设备",
        (UiLang::En, "bt_empty_title") => "No Paired Devices",
        (UiLang::Zh, "bt_empty_body") => "将设备设为可被发现后，它会出现在这里。",
        (UiLang::En, "bt_empty_body") => "Make a device discoverable and it will show up here.",
        (UiLang::Zh, "bt_off_hint") => "蓝牙已关闭，打开后可发现并配对设备。",
        (UiLang::En, "bt_off_hint") => "Bluetooth is off. Turn it on to discover and pair devices.",
        (UiLang::Zh, "resolution") => "分辨率",
        (UiLang::En, "resolution") => "Resolution",
        (UiLang::Zh, "refresh_rate") => "刷新率",
        (UiLang::En, "refresh_rate") => "Refresh Rate",
        (UiLang::Zh, "wifi_open") => "开放",
        (UiLang::En, "wifi_open") => "Open",
        (UiLang::Zh, "hidden_ssid") => "(隐藏网络)",
        (UiLang::En, "hidden_ssid") => "(Hidden network)",
        // ---- M3：电源 / 外观 / 日期时间 / 输入法 / 键盘鼠标 / 用户 ----
        (UiLang::Zh, "follow_system") => "跟随系统",
        (UiLang::En, "follow_system") => "Follow System",
        (UiLang::Zh, "pw_time_remain") => "预计可用",
        (UiLang::En, "pw_time_remain") => "Time remaining",
        (UiLang::Zh, "pw_source") => "供电",
        (UiLang::En, "pw_source") => "Power source",
        (UiLang::Zh, "pw_suspend_hint") => "休眠将使系统进入睡眠状态（可能需要授权）。",
        (UiLang::En, "pw_suspend_hint") => "Suspend puts the system to sleep (may require authorization).",
        (UiLang::Zh, "pw_state_charging") => "充电中",
        (UiLang::En, "pw_state_charging") => "Charging",
        (UiLang::Zh, "pw_state_discharging") => "放电中",
        (UiLang::En, "pw_state_discharging") => "Discharging",
        (UiLang::Zh, "pw_state_full") => "已充满",
        (UiLang::En, "pw_state_full") => "Fully charged",
        (UiLang::Zh, "pw_state_pending") => "等待充电",
        (UiLang::En, "pw_state_pending") => "Pending charge",
        (UiLang::Zh, "wday_0") => "周日",
        (UiLang::En, "wday_0") => "Sun",
        (UiLang::Zh, "wday_1") => "周一",
        (UiLang::En, "wday_1") => "Mon",
        (UiLang::Zh, "wday_2") => "周二",
        (UiLang::En, "wday_2") => "Tue",
        (UiLang::Zh, "wday_3") => "周三",
        (UiLang::En, "wday_3") => "Wed",
        (UiLang::Zh, "wday_4") => "周四",
        (UiLang::En, "wday_4") => "Thu",
        (UiLang::Zh, "wday_5") => "周五",
        (UiLang::En, "wday_5") => "Fri",
        (UiLang::Zh, "wday_6") => "周六",
        (UiLang::En, "wday_6") => "Sat",
        (UiLang::Zh, "im_section") => "输入法",
        (UiLang::En, "im_section") => "Input Method",
        (UiLang::Zh, "im_hint") => "Super+Space 或 Ctrl+Space 切换输入源。",
        (UiLang::En, "im_hint") => "Switch input sources with Super+Space or Ctrl+Space.",
        (UiLang::Zh, "im_sources") => "输入源",
        (UiLang::En, "im_sources") => "Input Sources",
        (UiLang::Zh, "im_current") => "当前",
        (UiLang::En, "im_current") => "Current",
        (UiLang::Zh, "im_switch") => "切换",
        (UiLang::En, "im_switch") => "Switch",
        (UiLang::Zh, "im_active_hint") => "当前使用中",
        (UiLang::En, "im_active_hint") => "In use",
        (UiLang::Zh, "im_click_hint") => "点击切换到此输入源",
        (UiLang::En, "im_click_hint") => "Click to switch to this source",
        (UiLang::Zh, "im_empty_title") => "没有已配置的输入源",
        (UiLang::En, "im_empty_title") => "No Input Sources",
        (UiLang::Zh, "im_empty_body") => "系统未报告可用输入源。",
        (UiLang::En, "im_empty_body") => "The system did not report any input sources.",
        (UiLang::Zh, "ime_src_us") => "英语（美式）",
        (UiLang::En, "ime_src_us") => "English (US)",
        (UiLang::Zh, "ime_src_cn") => "中文键盘",
        (UiLang::En, "ime_src_cn") => "Chinese Keyboard",
        (UiLang::Zh, "ime_src_pinyin") => "拼音",
        (UiLang::En, "ime_src_pinyin") => "Pinyin",
        (UiLang::Zh, "kb_section") => "键盘",
        (UiLang::En, "kb_section") => "Keyboard",
        (UiLang::Zh, "kb_repeat") => "按键重复间隔",
        (UiLang::En, "kb_repeat") => "Key Repeat Interval",
        (UiLang::Zh, "kb_delay") => "首次重复延迟",
        (UiLang::En, "kb_delay") => "Delay Until Repeat",
        (UiLang::Zh, "mouse_section") => "鼠标与触控板",
        (UiLang::En, "mouse_section") => "Mouse & Trackpad",
        (UiLang::Zh, "natural_scroll") => "自然滚动",
        (UiLang::En, "natural_scroll") => "Natural Scrolling",
        (UiLang::Zh, "natural_scroll_hint") => "内容方向随手指滚动（macOS 风格）",
        (UiLang::En, "natural_scroll_hint") => "Content tracks finger movement (macOS style)",
        (UiLang::Zh, "tap_to_click") => "轻触点击",
        (UiLang::En, "tap_to_click") => "Tap to Click",
        (UiLang::Zh, "tap_to_click_hint") => "触控板轻点即点击",
        (UiLang::En, "tap_to_click_hint") => "Tap the trackpad to click",
        (UiLang::Zh, "pointer_speed") => "指针速度",
        (UiLang::En, "pointer_speed") => "Pointer Speed",
        (UiLang::Zh, "pointer_speed_hint") => "向左更慢，向右更快。",
        (UiLang::En, "pointer_speed_hint") => "Slower to the left, faster to the right.",
        (UiLang::Zh, "users_session") => "当前会话",
        (UiLang::En, "users_session") => "Current Session",
        (UiLang::Zh, "available") => "可用",
        (UiLang::En, "available") => "Available",
        (UiLang::Zh, "not_detected") => "未检测到",
        (UiLang::En, "not_detected") => "Not Detected",
        (UiLang::Zh, "users_change_pwd") => "修改密码",
        (UiLang::En, "users_change_pwd") => "Change Password…",
        (UiLang::Zh, "users_local") => "本机登录用户",
        (UiLang::En, "users_local") => "Local Users",
        (UiLang::Zh, "users_empty_title") => "没有可显示的登录用户",
        (UiLang::En, "users_empty_title") => "No Login Users",
        (UiLang::Zh, "users_empty_body") => "系统账户列表为空。",
        (UiLang::En, "users_empty_body") => "The system account list is empty.",
        _ => "",
    }
}

/// Locale product label in the active UI language.
pub fn t_locale_name(lang: UiLang, locale: &str) -> String {
    let base = locale.split('.').next().unwrap_or(locale).trim();
    match base {
        "zh_CN" => t(lang, "lang_zh_cn").to_string(),
        "zh_TW" | "zh_HK" => t(lang, "lang_zh_tw").to_string(),
        "en_US" => t(lang, "lang_en_us").to_string(),
        "en_GB" => t(lang, "lang_en_gb").to_string(),
        "ja_JP" => "日本語".into(),
        "ko_KR" => "한국어".into(),
        "" | "(unset)" => t(lang, "unset").to_string(),
        _ => locale.to_string(),
    }
}

/// Keyboard layout label in the active UI language.
pub fn t_layout_name(lang: UiLang, layout: &str) -> String {
    let first = layout.split(',').next().unwrap_or(layout).trim();
    match first {
        "cn" => t(lang, "layout_cn").to_string(),
        "us" => t(lang, "layout_us").to_string(),
        "jp" => "日本語".into(),
        "kr" => "한국어".into(),
        "gb" => t(lang, "lang_en_gb").to_string(),
        "" | "(unset)" => t(lang, "unset").to_string(),
        _ => first.to_string(),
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
        assert_eq!(t(UiLang::En, "net_status"), "Network status");
        assert_eq!(t(UiLang::En, "system_language"), "System language");
        assert_eq!(t_locale_name(UiLang::En, "zh_CN.UTF-8"), "Simplified Chinese");
        assert_eq!(t_locale_name(UiLang::Zh, "en_US.UTF-8"), "英语（美国）");
        assert_eq!(t_layout_name(UiLang::En, "cn"), "Chinese");
        assert_eq!(t(UiLang::En, "hostname"), "Hostname");
        assert_eq!(t(UiLang::Zh, "hostname"), "主机名");
        assert_eq!(t(UiLang::En, "about_tagline"), "Our system · our upgrades · our settings");
        assert_ne!(t(UiLang::Zh, "about_settings_note"), t(UiLang::En, "about_settings_note"));
    }
}
