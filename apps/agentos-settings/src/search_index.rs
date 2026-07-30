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
    Users,
    About,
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
            Self::Users => "users",
            Self::About => "about",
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
            Self::Users => "用户",
            Self::About => "关于",
        }
    }

    pub fn all() -> &'static [SettingsPageId] {
        &[
            Self::SystemUpdate,
            Self::Network,
            Self::Bluetooth,
            Self::Display,
            Self::Sound,
            Self::Power,
            Self::Appearance,
            Self::DateTime,
            Self::Region,
            Self::Users,
            Self::About,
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
    pub keywords: &'static [&'static str],
}

/// Full include-now search corpus (shipped).
pub fn search_corpus() -> &'static [SearchEntry] {
    &[
        SearchEntry {
            page: SettingsPageId::SystemUpdate,
            control_id: "",
            title_zh: "系统更新",
            keywords: &["更新", "升级", "OTA", "检查更新", "立即更新", "版本", "update", "upgrade"],
        },
        SearchEntry {
            page: SettingsPageId::SystemUpdate,
            control_id: "check",
            title_zh: "检查更新",
            keywords: &["检查", "check", "有没有新版本"],
        },
        SearchEntry {
            page: SettingsPageId::Network,
            control_id: "",
            title_zh: "网络",
            keywords: &["网络", "WiFi", "Wi-Fi", "无线", "以太网", "nmcli", "连接"],
        },
        SearchEntry {
            page: SettingsPageId::Network,
            control_id: "wifi",
            title_zh: "Wi‑Fi 开关",
            keywords: &["wifi", "无线局域网", "关掉网络"],
        },
        SearchEntry {
            page: SettingsPageId::Network,
            control_id: "connections",
            title_zh: "已保存连接",
            keywords: &["连接", "SSID", "断开", "扫描", "rescan"],
        },
        SearchEntry {
            page: SettingsPageId::Bluetooth,
            control_id: "",
            title_zh: "蓝牙",
            keywords: &["蓝牙", "bluetooth", "耳机", "配对"],
        },
        SearchEntry {
            page: SettingsPageId::Display,
            control_id: "",
            title_zh: "显示",
            keywords: &["显示", "分辨率", "屏幕", "显示器", "xrandr"],
        },
        SearchEntry {
            page: SettingsPageId::Display,
            control_id: "mode",
            title_zh: "分辨率模式",
            keywords: &["1920", "1080", "模式", "mode"],
        },
        SearchEntry {
            page: SettingsPageId::Sound,
            control_id: "",
            title_zh: "声音",
            keywords: &["声音", "音量", "静音", "喇叭", "扬声器", "pactl"],
        },
        SearchEntry {
            page: SettingsPageId::Sound,
            control_id: "volume",
            title_zh: "音量",
            keywords: &["大声", "小声", "volume", "mute"],
        },
        SearchEntry {
            page: SettingsPageId::Power,
            control_id: "",
            title_zh: "电源",
            keywords: &["电源", "电池", "休眠", "suspend", "电量"],
        },
        SearchEntry {
            page: SettingsPageId::Appearance,
            control_id: "",
            title_zh: "外观",
            keywords: &["外观", "深色", "浅色", "主题", "配色", "dark", "light"],
        },
        SearchEntry {
            page: SettingsPageId::DateTime,
            control_id: "",
            title_zh: "日期与时间",
            keywords: &["时间", "日期", "时区", "NTP", "时钟"],
        },
        SearchEntry {
            page: SettingsPageId::DateTime,
            control_id: "timezone",
            title_zh: "时区",
            keywords: &["Asia/Shanghai", "UTC", "timezone"],
        },
        SearchEntry {
            page: SettingsPageId::Region,
            control_id: "",
            title_zh: "语言与区域",
            keywords: &["语言", "区域", "locale", "中文", "LANG", "键盘"],
        },
        SearchEntry {
            page: SettingsPageId::Users,
            control_id: "",
            title_zh: "用户",
            keywords: &["用户", "账户", "密码", "passwd", "登录"],
        },
        SearchEntry {
            page: SettingsPageId::About,
            control_id: "",
            title_zh: "关于",
            keywords: &["关于", "主机名", "内核", "版本号", "about"],
        },
    ]
}

fn normalize(q: &str) -> String {
    q.trim().to_lowercase()
}

/// Match score: higher = better. 0 = no match.
pub fn score_entry(query: &str, e: &SearchEntry) -> u32 {
    let q = normalize(query);
    if q.is_empty() {
        return 0;
    }
    let mut score = 0u32;
    let title = e.title_zh.to_lowercase();
    let id = e.page.as_str();
    let page_title = e.page.title_zh().to_lowercase();

    if title == q || id == q {
        score = score.max(100);
    }
    if title.contains(&q) {
        score = score.max(80);
    }
    if page_title.contains(&q) {
        score = score.max(70);
    }
    if id.contains(&q) {
        score = score.max(75);
    }
    for kw in e.keywords {
        let k = kw.to_lowercase();
        if k == q {
            score = score.max(90);
        } else if k.contains(&q) || q.contains(&k) {
            score = score.max(60);
        }
    }
    if !e.control_id.is_empty() && e.control_id.to_lowercase().contains(&q) {
        score = score.max(65);
    }
    score
}

/// Search results ordered by score desc, page then control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub page: SettingsPageId,
    pub control_id: &'static str,
    pub title_zh: &'static str,
    pub score: u32,
}

/// Resolve query → hits (empty query → empty; never invent pages).
pub fn search_settings(query: &str) -> Vec<SearchHit> {
    let mut hits: Vec<SearchHit> = search_corpus()
        .iter()
        .filter_map(|e| {
            let s = score_entry(query, e);
            if s == 0 {
                None
            } else {
                Some(SearchHit {
                    page: e.page,
                    control_id: e.control_id,
                    title_zh: e.title_zh,
                    score: s,
                })
            }
        })
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title_zh.cmp(b.title_zh)));
    // de-dupe by (page, control)
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| seen.insert((h.page.as_str(), h.control_id)));
    hits
}

/// Best page for query, if any.
pub fn resolve_page(query: &str) -> Option<SettingsPageId> {
    search_settings(query).into_iter().next().map(|h| h.page)
}

/// Related pages (cross-link / deep-link style).
pub fn related_pages(page: SettingsPageId) -> &'static [SettingsPageId] {
    match page {
        SettingsPageId::SystemUpdate => &[SettingsPageId::About, SettingsPageId::Power],
        SettingsPageId::Network => &[SettingsPageId::Bluetooth, SettingsPageId::About],
        SettingsPageId::Bluetooth => &[SettingsPageId::Network, SettingsPageId::Sound],
        SettingsPageId::Display => &[SettingsPageId::Power, SettingsPageId::Appearance],
        SettingsPageId::Sound => &[SettingsPageId::Bluetooth, SettingsPageId::Display],
        SettingsPageId::Power => &[SettingsPageId::Display, SettingsPageId::SystemUpdate],
        SettingsPageId::Appearance => &[SettingsPageId::Display, SettingsPageId::Region],
        SettingsPageId::DateTime => &[SettingsPageId::Region, SettingsPageId::About],
        SettingsPageId::Region => &[SettingsPageId::DateTime, SettingsPageId::Users],
        SettingsPageId::Users => &[SettingsPageId::About, SettingsPageId::Region],
        SettingsPageId::About => &[SettingsPageId::SystemUpdate, SettingsPageId::Users],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_covers_all_include_now_pages() {
        let mut pages = std::collections::HashSet::new();
        for e in search_corpus() {
            pages.insert(e.page);
        }
        for p in SettingsPageId::all() {
            assert!(pages.contains(p), "missing page {}", p.as_str());
        }
    }

    #[test]
    fn search_chinese_wifi_jumps_network() {
        let hits = search_settings("Wi‑Fi");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].page, SettingsPageId::Network);
        assert_eq!(resolve_page("无线"), Some(SettingsPageId::Network));
    }

    #[test]
    fn search_ota_and_ids() {
        assert_eq!(resolve_page("检查更新"), Some(SettingsPageId::SystemUpdate));
        assert_eq!(resolve_page("system_update"), Some(SettingsPageId::SystemUpdate));
        assert_eq!(resolve_page("时区"), Some(SettingsPageId::DateTime));
        assert_eq!(resolve_page("蓝牙"), Some(SettingsPageId::Bluetooth));
        assert_eq!(resolve_page("音量"), Some(SettingsPageId::Sound));
        assert_eq!(resolve_page("深色"), Some(SettingsPageId::Appearance));
        assert_eq!(resolve_page("密码"), Some(SettingsPageId::Users));
        assert_eq!(resolve_page("主机名"), Some(SettingsPageId::About));
    }

    #[test]
    fn empty_query_no_hits() {
        assert!(search_settings("").is_empty());
        assert!(search_settings("   ").is_empty());
        assert!(resolve_page("完全不存在的设置xyzzy").is_none());
    }

    #[test]
    fn related_links_nonempty_for_all() {
        for p in SettingsPageId::all() {
            assert!(!related_pages(*p).is_empty(), "{}", p.as_str());
        }
    }
}
