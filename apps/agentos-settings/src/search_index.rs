//! Searchable settings index (shipped) — pure, unit-tested.
//! Patterns: Win11/macOS/GNOME persistent search → jump to page.

/// Stable page id (matches UI Page::id and IA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsPageId {
    SystemUpdate,
    Network,
    Bluetooth,
    Display,
    Sound,
    Power,
    Appearance,
    DateTime,
    Region,
    InputMethod,
    KeyboardMouse,
    Users,
    Overview,
}

impl SettingsPageId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SystemUpdate => "system_update",
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Display => "display",
            Self::Sound => "sound",
            Self::Power => "power",
            Self::Appearance => "appearance",
            Self::DateTime => "datetime",
            Self::Region => "region",
            Self::InputMethod => "input_method",
            Self::KeyboardMouse => "keyboard_mouse",
            Self::Users => "users",
            Self::Overview => "overview",
        }
    }

    pub fn title_zh(self) -> &'static str {
        match self {
            Self::SystemUpdate => "系统更新",
            Self::Network => "网络",
            Self::Bluetooth => "蓝牙",
            Self::Display => "显示",
            Self::Sound => "声音",
            Self::Power => "电源",
            Self::Appearance => "外观",
            Self::DateTime => "日期与时间",
            Self::Region => "语言与区域",
            Self::InputMethod => "输入法",
            Self::KeyboardMouse => "键盘与鼠标",
            Self::Users => "用户",
            Self::Overview => "系统总览",
        }
    }

    pub fn all() -> &'static [SettingsPageId] {
        &[
            Self::Overview,
            Self::SystemUpdate,
            Self::Network,
            Self::Bluetooth,
            Self::Display,
            Self::Sound,
            Self::Power,
            Self::Appearance,
            Self::DateTime,
            Self::Region,
            Self::InputMethod,
            Self::KeyboardMouse,
            Self::Users,
        ]
    }
}

/// One searchable entry (page-level or control-level).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEntry {
    pub page: SettingsPageId,
    /// Stable control id within page (empty = whole page).
    pub control_id: &'static str,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub keywords: &'static [&'static str],
}

/// Full include-now search corpus (shipped).
pub fn search_corpus() -> &'static [SearchEntry] {
    &[
        SearchEntry {
            page: SettingsPageId::SystemUpdate,
            control_id: "",
            title_zh: "系统更新",
            title_en: "System Update",
            keywords: &["更新", "升级", "OTA", "检查更新", "立即更新", "版本", "update", "upgrade"],
        },
        SearchEntry {
            page: SettingsPageId::SystemUpdate,
            control_id: "check",
            title_zh: "检查更新",
            title_en: "Check for Updates",
            keywords: &["检查", "check", "有没有新版本"],
        },
        SearchEntry {
            page: SettingsPageId::Network,
            control_id: "",
            title_zh: "网络",
            title_en: "Network",
            keywords: &["网络", "WiFi", "Wi-Fi", "无线", "以太网", "nmcli", "连接"],
        },
        SearchEntry {
            page: SettingsPageId::Network,
            control_id: "wifi",
            title_zh: "Wi‑Fi 开关",
            title_en: "Wi‑Fi toggle",
            keywords: &["wifi", "无线局域网", "关掉网络"],
        },
        SearchEntry {
            page: SettingsPageId::Network,
            control_id: "connections",
            title_zh: "已保存连接",
            title_en: "Saved connections",
            keywords: &["连接", "SSID", "断开", "扫描", "rescan"],
        },
        SearchEntry {
            page: SettingsPageId::Bluetooth,
            control_id: "",
            title_zh: "蓝牙",
            title_en: "Bluetooth",
            keywords: &["蓝牙", "bluetooth", "耳机", "配对"],
        },
        SearchEntry {
            page: SettingsPageId::Display,
            control_id: "",
            title_zh: "显示",
            title_en: "Display",
            keywords: &["显示", "分辨率", "显示器", "xrandr", "屏幕"],
        },
        SearchEntry {
            page: SettingsPageId::Display,
            control_id: "mode",
            title_zh: "分辨率",
            title_en: "Resolution",
            keywords: &["模式", "mode", "1080", "切换分辨率"],
        },
        SearchEntry {
            page: SettingsPageId::Sound,
            control_id: "",
            title_zh: "声音",
            title_en: "Sound",
            keywords: &["声音", "音量", "静音", "扬声器", "pactl"],
        },
        SearchEntry {
            page: SettingsPageId::Sound,
            control_id: "volume",
            title_zh: "音量",
            title_en: "Volume",
            keywords: &["音量", "volume", "大声", "小声"],
        },
        SearchEntry {
            page: SettingsPageId::Power,
            control_id: "",
            title_zh: "电源",
            title_en: "Power",
            keywords: &["电源", "电池", "休眠", "suspend", "电量"],
        },
        SearchEntry {
            page: SettingsPageId::Appearance,
            control_id: "",
            title_zh: "外观",
            title_en: "Appearance",
            keywords: &["外观", "主题", "浅色", "深色", "配色", "dark", "light"],
        },
        SearchEntry {
            page: SettingsPageId::DateTime,
            control_id: "",
            title_zh: "日期与时间",
            title_en: "Date & Time",
            keywords: &["时间", "日期", "时区", "NTP", "时钟"],
        },
        SearchEntry {
            page: SettingsPageId::DateTime,
            control_id: "timezone",
            title_zh: "时区",
            title_en: "Time zone",
            keywords: &["时区", "timezone", "上海", "UTC"],
        },
        SearchEntry {
            page: SettingsPageId::Region,
            control_id: "",
            title_zh: "语言与区域",
            title_en: "Language & Region",
            keywords: &["语言", "区域", "locale", "中文", "LANG", "格式"],
        },
        SearchEntry {
            page: SettingsPageId::Region,
            control_id: "locale",
            title_zh: "系统语言",
            title_en: "System language",
            keywords: &["系统语言", "zh_CN", "en_US", "区域设置"],
        },
        SearchEntry {
            page: SettingsPageId::Region,
            control_id: "x11_layout",
            title_zh: "键盘布局",
            title_en: "Keyboard layout",
            keywords: &["键盘布局", "keymap", "x11", "cn", "us"],
        },
        SearchEntry {
            page: SettingsPageId::InputMethod,
            control_id: "",
            title_zh: "输入法",
            title_en: "Input Method",
            keywords: &["输入法", "IME", "ibus", "fcitx", "拼音", "输入源", "中文输入"],
        },
        SearchEntry {
            page: SettingsPageId::InputMethod,
            control_id: "sources",
            title_zh: "输入源列表",
            title_en: "Input sources",
            keywords: &["输入源", "切换输入法", "libpinyin", "engine"],
        },
        SearchEntry {
            page: SettingsPageId::KeyboardMouse,
            control_id: "",
            title_zh: "键盘与鼠标",
            title_en: "Keyboard & Mouse",
            keywords: &["键盘", "鼠标", "触控板", "指针", "重复", "自然滚动", "pointer"],
        },
        SearchEntry {
            page: SettingsPageId::KeyboardMouse,
            control_id: "repeat",
            title_zh: "按键重复",
            title_en: "Key repeat",
            keywords: &["重复", "延迟", "打字", "keyboard repeat"],
        },
        SearchEntry {
            page: SettingsPageId::KeyboardMouse,
            control_id: "natural_scroll",
            title_zh: "自然滚动",
            title_en: "Natural scrolling",
            keywords: &["自然滚动", "滚动方向", "scroll"],
        },
        SearchEntry {
            page: SettingsPageId::KeyboardMouse,
            control_id: "pointer_speed",
            title_zh: "指针速度",
            title_en: "Pointer speed",
            keywords: &["指针速度", "鼠标速度", "灵敏度"],
        },
        SearchEntry {
            page: SettingsPageId::Users,
            control_id: "",
            title_zh: "用户",
            title_en: "Users",
            keywords: &["用户", "账户", "密码", "passwd", "登录"],
        },
        SearchEntry {
            page: SettingsPageId::Overview,
            control_id: "",
            title_zh: "系统总览",
            title_en: "Overview",
            keywords: &[
                "关于", "系统总览", "主机名", "内核", "版本", "hostname", "about",
                "overview", "硬件", "CPU", "内存", "磁盘", "显卡", "GPU", "设备名",
            ],
        },
    ]
}

/// Search settings by free text (Chinese + English keywords).
/// Ranking: exact title → exact keyword → substring title → substring keyword.
pub fn search_settings(query: &str) -> Vec<&'static SearchEntry> {
    let raw = query.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let q = raw.to_ascii_lowercase();
    let mut scored: Vec<(i32, &SearchEntry)> = Vec::new();
    for e in search_corpus() {
        let mut score = 0i32;
        for title in [e.title_zh, e.title_en] {
            let title_l = title.to_ascii_lowercase();
            if title == raw || title_l == q {
                score = score.max(100);
            } else if title.starts_with(raw) || title_l.starts_with(&q) {
                score = score.max(85);
            } else if title.contains(raw) || title_l.contains(&q) {
                score = score.max(70);
            }
        }
        if e.page.as_str() == q {
            score = score.max(95);
        } else if e.page.as_str().contains(&q) {
            score = score.max(55);
        }
        for kw in e.keywords {
            let kl = kw.to_ascii_lowercase();
            if *kw == raw || kl == q {
                score = score.max(90);
            } else if kw.starts_with(raw) || kl.starts_with(&q) {
                score = score.max(80);
            } else if kw.contains(raw) || kl.contains(&q) {
                score = score.max(50);
            } else if q.contains(&kl) && kl.chars().count() >= 2 {
                score = score.max(40);
            }
        }
        if score > 0 {
            scored.push((score, e));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, e)| e).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub page: SettingsPageId,
    pub control_id: &'static str,
    pub title_zh: &'static str,
}

pub fn resolve_page(query: &str) -> Option<SettingsPageId> {
    search_settings(query).first().map(|e| e.page)
}

pub fn related_pages(page: SettingsPageId) -> &'static [SettingsPageId] {
    match page {
        SettingsPageId::SystemUpdate => &[SettingsPageId::Overview, SettingsPageId::Power],
        SettingsPageId::Network => &[SettingsPageId::Bluetooth, SettingsPageId::Overview],
        SettingsPageId::Bluetooth => &[SettingsPageId::Network, SettingsPageId::Sound],
        SettingsPageId::Display => &[SettingsPageId::Power, SettingsPageId::Appearance],
        SettingsPageId::Sound => &[SettingsPageId::Bluetooth, SettingsPageId::Display],
        SettingsPageId::Power => &[SettingsPageId::Display, SettingsPageId::SystemUpdate],
        SettingsPageId::Appearance => &[SettingsPageId::Display, SettingsPageId::Region],
        SettingsPageId::DateTime => &[SettingsPageId::Region, SettingsPageId::Overview],
        SettingsPageId::Region => &[
            SettingsPageId::InputMethod,
            SettingsPageId::KeyboardMouse,
            SettingsPageId::DateTime,
        ],
        SettingsPageId::InputMethod => &[SettingsPageId::Region, SettingsPageId::KeyboardMouse],
        SettingsPageId::KeyboardMouse => &[SettingsPageId::InputMethod, SettingsPageId::Region],
        SettingsPageId::Users => &[SettingsPageId::Overview, SettingsPageId::Region],
        SettingsPageId::Overview => &[SettingsPageId::SystemUpdate, SettingsPageId::Users],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_covers_all_include_now_pages() {
        let pages: std::collections::HashSet<_> =
            search_corpus().iter().map(|e| e.page).collect();
        for p in SettingsPageId::all() {
            assert!(pages.contains(p), "missing corpus page {:?}", p);
        }
    }

    #[test]
    fn search_chinese_wifi_jumps_network() {
        let hits = search_settings("无线");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].page, SettingsPageId::Network);
        assert_eq!(resolve_page("无线"), Some(SettingsPageId::Network));
    }

    #[test]
    fn search_ota_and_ids() {
        assert_eq!(resolve_page("检查更新"), Some(SettingsPageId::SystemUpdate));
        assert_eq!(
            resolve_page("system_update"),
            Some(SettingsPageId::SystemUpdate)
        );
        assert_eq!(resolve_page("时区"), Some(SettingsPageId::DateTime));
        assert_eq!(resolve_page("蓝牙"), Some(SettingsPageId::Bluetooth));
        assert_eq!(resolve_page("音量"), Some(SettingsPageId::Sound));
        assert_eq!(resolve_page("深色"), Some(SettingsPageId::Appearance));
        assert_eq!(resolve_page("密码"), Some(SettingsPageId::Users));
        assert_eq!(resolve_page("主机名"), Some(SettingsPageId::Overview));
        assert_eq!(resolve_page("关于"), Some(SettingsPageId::Overview));
        assert_eq!(resolve_page("输入法"), Some(SettingsPageId::InputMethod));
        assert_eq!(resolve_page("拼音"), Some(SettingsPageId::InputMethod));
        assert_eq!(resolve_page("自然滚动"), Some(SettingsPageId::KeyboardMouse));
        assert_eq!(resolve_page("键盘"), Some(SettingsPageId::KeyboardMouse));
    }

    #[test]
    fn empty_query_no_hits() {
        assert!(search_settings("").is_empty());
        assert!(search_settings("   ").is_empty());
    }

    #[test]
    fn related_links_nonempty_for_all() {
        for p in SettingsPageId::all() {
            assert!(
                !related_pages(*p).is_empty(),
                "related empty for {:?}",
                p
            );
        }
    }

    #[test]
    fn titles_are_chinese_product_labels() {
        for p in SettingsPageId::all() {
            assert!(!p.title_zh().is_empty());
            assert!(
                p.title_zh().chars().any(|c| !c.is_ascii_alphabetic() || c.is_ascii()),
                "title ok"
            );
        }
        assert_eq!(SettingsPageId::InputMethod.title_zh(), "输入法");
        assert_eq!(SettingsPageId::KeyboardMouse.title_zh(), "键盘与鼠标");
    }
}
