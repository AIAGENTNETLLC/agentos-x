//! AgentOS Settings — native system settings UI (product path).
//!
//! **Not** gnome-control-center / agentos-control-center fork.
//! Include-now panels use host adapters (NM / BlueZ / xrandr / pactl / UPower / …).
//! Decision: delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md
//! IA: delivery/ANALYSIS_AgentOS_X_设置面板_跨OS信息架构_2026-07-30.md

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
mod i18n;
mod linkage;
mod ota_logic;
mod search_index;
mod theme;

use eframe::egui;
use host::{
    connection_down, connection_up, curated_locales, curated_timezones, cycle_next_mode,
    device_display_state, layout_display_name, list_system_locales, locale_display_name,
    locale_session_note, probe_appearance, probe_bluetooth, probe_datetime, probe_display,
    probe_input_method, probe_keyboard, probe_locale, probe_network, probe_pointer, probe_power,
    probe_sound, probe_users, probe_wifi_list, request_password_change, scheme_to_chrome_mode,
    set_bluetooth_powered, set_color_scheme, set_current_input_source, set_display_mode,
    set_keyboard_delay, set_keyboard_repeat_interval, set_muted, set_natural_scroll,
    set_networking_enabled, set_ntp, set_pointer_speed, set_system_locale, set_tap_to_click,
    set_timezone, set_volume_pct, set_wifi_enabled, set_x11_layout, suspend_system,
    timezone_display_name, wifi_rescan, AppearanceState, BluetoothState,
    ChromeMode as HostChromeMode, ColorScheme, DateTimeState, DisplayState, InputMethodState,
    KeyboardState, LocaleState, NetworkState, PointerState, PowerState, SoundState, UsersState,
    WifiAccessPoint,
};
use ota_logic::{
    extract_gdbus_string, interpret_check_json_lang, interpret_status_json_lang,
    pick_version_from_stamps,
};
use i18n::{t, t_nav_group, t_page_subtitle, t_page_title, ui_lang_from_session, UiLang};
use linkage::{linkage_status_line, ApplyOutcome};
use search_index::{related_pages, search_settings, SettingsPageId};
use theme::{ChromeMode, SIDEBAR_W, ACCENT};
use serde_json::Value;
use std::process::Command;
use std::time::{Duration, Instant};

fn detect_ui_lang() -> UiLang {
    let (sys, env_lang) = match probe_locale() {
        Ok(st) => (st.system_locale, st.lang_env),
        Err(_) => (String::new(), std::env::var("LANG").unwrap_or_default()),
    };
    let language = std::env::var("LANGUAGE").unwrap_or_default();
    ui_lang_from_session(&sys, &env_lang, &language)
}

fn main() -> eframe::Result<()> {
    let initial_lang = detect_ui_lang();
    let window_title = t(initial_lang, "app_title");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([860.0, 560.0])
            .with_title(window_title),
        ..Default::default()
    };
    eframe::run_native(
        window_title,
        options,
        Box::new(|cc| {
            let mut fonts = egui::FontDefinitions::default();
            for candidate in [
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                "/System/Library/Fonts/PingFang.ttc",
            ] {
                if let Ok(data) = std::fs::read(candidate) {
                    fonts
                        .font_data
                        .insert("cjk".to_owned(), egui::FontData::from_owned(data));
                    fonts
                        .families
                        .entry(egui::FontFamily::Proportional)
                        .or_default()
                        .insert(0, "cjk".to_owned());
                    fonts
                        .families
                        .entry(egui::FontFamily::Monospace)
                        .or_default()
                        .push("cjk".to_owned());
                    break;
                }
            }
            cc.egui_ctx.set_fonts(fonts);
            let app = SettingsApp::new();
            let mode = match app.chrome_mode {
                ChromeMode::Light => ChromeMode::Light,
                ChromeMode::Dark => ChromeMode::Dark,
            };
            theme::apply_agentos_visuals(&cc.egui_ctx, mode);
            Ok(Box::new(app))
        }),
    )
}

/// Sidebar pages = IA include-now set (order locked in ANALYSIS).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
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
    About,
}

impl Page {
    fn id(self) -> &'static str {
        match self {
            Page::SystemUpdate => "system_update",
            Page::Network => "network",
            Page::Bluetooth => "bluetooth",
            Page::Display => "display",
            Page::Sound => "sound",
            Page::Power => "power",
            Page::Appearance => "appearance",
            Page::DateTime => "datetime",
            Page::Region => "region",
            Page::InputMethod => "input_method",
            Page::KeyboardMouse => "keyboard_mouse",
            Page::Users => "users",
            Page::About => "about",
        }
    }

    fn title(self, lang: UiLang) -> &'static str {
        t_page_title(lang, self.id())
    }

    fn all() -> &'static [Page] {
        &[
            Page::SystemUpdate,
            Page::Network,
            Page::Bluetooth,
            Page::Display,
            Page::Sound,
            Page::Power,
            Page::Appearance,
            Page::DateTime,
            Page::Region,
            Page::InputMethod,
            Page::KeyboardMouse,
            Page::Users,
            Page::About,
        ]
    }

    fn icon(self) -> &'static str {
        match self {
            Page::SystemUpdate => "↻",
            Page::Network => "◈",
            Page::Bluetooth => "⁕",
            Page::Display => "▣",
            Page::Sound => "♪",
            Page::Power => "⚡",
            Page::Appearance => "◐",
            Page::DateTime => "◷",
            Page::Region => "文",
            Page::InputMethod => "拼",
            Page::KeyboardMouse => "⌨",
            Page::Users => "◎",
            Page::About => "◆",
        }
    }

    fn subtitle(self, lang: UiLang) -> &'static str {
        t_page_subtitle(lang, self.id())
    }

    fn nav_group_key(self) -> &'static str {
        match self {
            Page::SystemUpdate | Page::About => "system",
            Page::Network | Page::Bluetooth | Page::Display | Page::Sound | Page::Power => "devices",
            Page::Appearance | Page::DateTime => "personal",
            Page::Region | Page::InputMethod | Page::KeyboardMouse => "lang_input",
            Page::Users => "account",
        }
    }

    fn nav_group(self, lang: UiLang) -> &'static str {
        t_nav_group(lang, self.nav_group_key())
    }

    fn to_id(self) -> SettingsPageId {
        match self {
            Page::SystemUpdate => SettingsPageId::SystemUpdate,
            Page::Network => SettingsPageId::Network,
            Page::Bluetooth => SettingsPageId::Bluetooth,
            Page::Display => SettingsPageId::Display,
            Page::Sound => SettingsPageId::Sound,
            Page::Power => SettingsPageId::Power,
            Page::Appearance => SettingsPageId::Appearance,
            Page::DateTime => SettingsPageId::DateTime,
            Page::Region => SettingsPageId::Region,
            Page::InputMethod => SettingsPageId::InputMethod,
            Page::KeyboardMouse => SettingsPageId::KeyboardMouse,
            Page::Users => SettingsPageId::Users,
            Page::About => SettingsPageId::About,
        }
    }

    fn from_id(id: SettingsPageId) -> Self {
        match id {
            SettingsPageId::SystemUpdate => Page::SystemUpdate,
            SettingsPageId::Network => Page::Network,
            SettingsPageId::Bluetooth => Page::Bluetooth,
            SettingsPageId::Display => Page::Display,
            SettingsPageId::Sound => Page::Sound,
            SettingsPageId::Power => Page::Power,
            SettingsPageId::Appearance => Page::Appearance,
            SettingsPageId::DateTime => Page::DateTime,
            SettingsPageId::Region => Page::Region,
            SettingsPageId::InputMethod => Page::InputMethod,
            SettingsPageId::KeyboardMouse => Page::KeyboardMouse,
            SettingsPageId::Users => Page::Users,
            SettingsPageId::About => Page::About,
        }
    }
}

struct OtaUi {
    busy: bool,
    status_line: String,
    current_version: String,
    target_version: String,
    notes: String,
    size_label: String,
    last_error: String,
    update_available: bool,
    progress: f32,
    last_poll: Instant,
}

impl Default for OtaUi {
    fn default() -> Self {
        Self {
            busy: false,
            status_line: String::new(),
            current_version: read_host_version(),
            target_version: String::new(),
            notes: String::new(),
            size_label: String::new(),
            last_error: String::new(),
            update_available: false,
            progress: 0.0,
            last_poll: Instant::now() - Duration::from_secs(10),
        }
    }
}

struct PanelCache {
    network: Option<Result<NetworkState, String>>,
    wifi_list: Option<Result<Vec<WifiAccessPoint>, String>>,
    bluetooth: Option<Result<BluetoothState, String>>,
    display: Option<Result<DisplayState, String>>,
    sound: Option<Result<SoundState, String>>,
    power: Option<Result<PowerState, String>>,
    appearance: Option<Result<AppearanceState, String>>,
    datetime: Option<Result<DateTimeState, String>>,
    locale: Option<Result<LocaleState, String>>,
    locale_choices: Vec<String>,
    input_method: Option<Result<InputMethodState, String>>,
    keyboard: Option<Result<KeyboardState, String>>,
    pointer: Option<Result<PointerState, String>>,
    users: Option<Result<UsersState, String>>,
    action_msg: String,
    action_ok: bool,
    timezone_input: String,
    locale_input: String,
    volume_slider: f32,
    pointer_speed_slider: f32,
}

impl Default for PanelCache {
    fn default() -> Self {
        Self {
            network: None,
            wifi_list: None,
            bluetooth: None,
            display: None,
            sound: None,
            power: None,
            appearance: None,
            datetime: None,
            locale: None,
            locale_choices: curated_locales().iter().map(|s| (*s).to_string()).collect(),
            input_method: None,
            keyboard: None,
            pointer: None,
            users: None,
            action_msg: String::new(),
            action_ok: false,
            timezone_input: String::new(),
            locale_input: String::new(),
            volume_slider: 50.0,
            pointer_speed_slider: 0.0,
        }
    }
}

struct SettingsApp {
    page: Page,
    ota: OtaUi,
    host_version: String,
    hostname: String,
    kernel: String,
    panels: PanelCache,
    search_query: String,
    chrome_mode: ChromeMode,
    /// pending chrome apply on next frame (true linkage of appearance)
    pending_chrome: Option<ChromeMode>,
    /// Product UI language — follows system locale (zh/en).
    ui_lang: UiLang,
}

impl SettingsApp {
    fn new() -> Self {
        let scheme = probe_appearance().ok().and_then(|a| a.color_scheme);
        let host_mode = scheme_to_chrome_mode(scheme);
        let chrome_mode = match host_mode {
            HostChromeMode::Light => ChromeMode::Light,
            HostChromeMode::Dark => ChromeMode::Dark,
        };
        Self {
            page: Page::SystemUpdate,
            ota: OtaUi::default(),
            host_version: read_host_version(),
            hostname: read_hostname(),
            kernel: read_kernel(),
            panels: PanelCache::default(),
            search_query: String::new(),
            chrome_mode,
            pending_chrome: None,
            ui_lang: detect_ui_lang(),
        }
    }

    fn sync_ui_lang_from_locale(&mut self) {
        if let Some(Ok(st)) = &self.panels.locale {
            let language = std::env::var("LANGUAGE").unwrap_or_default();
            self.ui_lang = ui_lang_from_session(&st.system_locale, &st.lang_env, &language);
        }
    }

    fn apply_chrome(&mut self, ctx: &egui::Context, mode: ChromeMode) {
        self.chrome_mode = mode;
        theme::apply_agentos_visuals(ctx, mode);
    }

    fn sync_chrome_from_appearance(&mut self, ctx: &egui::Context) {
        if let Some(Ok(st)) = &self.panels.appearance {
            let mode = match scheme_to_chrome_mode(st.color_scheme) {
                HostChromeMode::Light => ChromeMode::Light,
                HostChromeMode::Dark => ChromeMode::Dark,
            };
            if mode != self.chrome_mode {
                self.apply_chrome(ctx, mode);
            }
        }
    }


    fn refresh_page(&mut self) {
        // keep action_msg for linkage feedback; clear only explicit nav
        match self.page {
            Page::Network => {
                self.panels.network = Some(probe_network().map_err(|e| e.message));
                self.panels.wifi_list = Some(probe_wifi_list().map_err(|e| e.message));
            }
            Page::Bluetooth => {
                self.panels.bluetooth = Some(probe_bluetooth().map_err(|e| e.message));
            }
            Page::Display => {
                self.panels.display = Some(probe_display().map_err(|e| e.message));
            }
            Page::Sound => {
                let r = probe_sound().map_err(|e| e.message);
                if let Ok(ref s) = r {
                    self.panels.volume_slider = s.volume_pct as f32;
                }
                self.panels.sound = Some(r);
            }
            Page::Power => {
                self.panels.power = Some(probe_power().map_err(|e| e.message));
            }
            Page::Appearance => {
                self.panels.appearance = Some(probe_appearance().map_err(|e| e.message));
            }
            Page::DateTime => {
                let r = probe_datetime().map_err(|e| e.message);
                if let Ok(ref d) = r {
                    self.panels.timezone_input = d.time_zone.clone();
                }
                self.panels.datetime = Some(r);
            }
            Page::Region => {
                let r = probe_locale().map_err(|e| e.message);
                if let Ok(ref l) = r {
                    self.panels.locale_input = if l.system_locale.is_empty() {
                        l.lang_env.clone()
                    } else {
                        l.system_locale.clone()
                    };
                }
                self.panels.locale = Some(r);
                self.panels.locale_choices = list_system_locales();
            }
            Page::InputMethod => {
                self.panels.input_method = Some(probe_input_method().map_err(|e| e.message));
            }
            Page::KeyboardMouse => {
                self.panels.keyboard = Some(probe_keyboard().map_err(|e| e.message));
                let r = probe_pointer().map_err(|e| e.message);
                if let Ok(ref p) = r {
                    if let Some(s) = p.speed {
                        self.panels.pointer_speed_slider = s;
                    }
                }
                self.panels.pointer = Some(r);
            }
            Page::Users => {
                self.panels.users = Some(probe_users().map_err(|e| e.message));
            }
            Page::About => {
                self.host_version = read_host_version();
                self.hostname = read_hostname();
                self.kernel = read_kernel();
            }
            Page::SystemUpdate => {
                self.poll_ota_status();
            }
        }
    }

    fn ensure_loaded(&mut self) {
        let need = match self.page {
            Page::Network => self.panels.network.is_none(),
            Page::Bluetooth => self.panels.bluetooth.is_none(),
            Page::Display => self.panels.display.is_none(),
            Page::Sound => self.panels.sound.is_none(),
            Page::Power => self.panels.power.is_none(),
            Page::Appearance => self.panels.appearance.is_none(),
            Page::DateTime => self.panels.datetime.is_none(),
            Page::Region => self.panels.locale.is_none(),
            Page::InputMethod => self.panels.input_method.is_none(),
            Page::KeyboardMouse => {
                self.panels.keyboard.is_none() || self.panels.pointer.is_none()
            }
            Page::Users => self.panels.users.is_none(),
            Page::About | Page::SystemUpdate => false,
        };
        if need {
            self.refresh_page();
        }
    }

    fn ota_en(&self) -> bool {
        self.ui_lang == UiLang::En
    }

    fn ota_check(&mut self) {
        self.ota.busy = true;
        let en = self.ota_en();
        self.ota.status_line = if en {
            "Checking for updates…".into()
        } else {
            "正在检查更新…".into()
        };
        self.ota.last_error.clear();
        match dbus_check() {
            Ok(info) => {
                let view = interpret_check_json_lang(&info, en);
                self.ota.update_available = view.update_available;
                self.ota.target_version = view.target_version;
                self.ota.size_label = view.size_label;
                self.ota.notes = view.notes;
                self.ota.status_line = view.status_line;
                if let Ok(st) = dbus_get_status() {
                    let sv = interpret_status_json_lang(&st, en);
                    if let Some(c) = sv.current_version {
                        self.ota.current_version = c.clone();
                        self.host_version = c;
                    }
                }
            }
            Err(e) => {
                self.ota.update_available = false;
                self.ota.last_error = e.clone();
                self.ota.status_line = if en {
                    format!("Check failed: {e}")
                } else {
                    format!("检查失败：{e}")
                };
            }
        }
        self.ota.busy = false;
    }

    fn ota_apply(&mut self) {
        let en = self.ota_en();
        if !self.ota.update_available {
            self.ota.status_line = if en {
                "No installable update".into()
            } else {
                "没有可安装的更新".into()
            };
            return;
        }
        self.ota.busy = true;
        self.ota.status_line = if en {
            "Downloading and installing…".into()
        } else {
            "正在下载并安装更新…".into()
        };
        self.ota.last_error.clear();
        match dbus_download() {
            Ok(()) => {
                self.ota.status_line = if en {
                    "Update submitted; refreshing status…".into()
                } else {
                    "更新已提交，正在刷新状态…".into()
                };
                self.poll_ota_status();
            }
            Err(e) => {
                self.ota.last_error = e.clone();
                self.ota.status_line = if en {
                    format!("Update failed: {e}")
                } else {
                    format!("更新失败：{e}")
                };
            }
        }
        self.ota.busy = false;
    }

    fn poll_ota_status(&mut self) {
        let en = self.ota_en();
        match dbus_get_status() {
            Ok(st) => {
                let sv = interpret_status_json_lang(&st, en);
                if let Some(c) = sv.current_version {
                    self.ota.current_version = c;
                }
                if let Some(t) = sv.target_version {
                    self.ota.target_version = t;
                }
                self.ota.progress = sv.progress;
                let idle_ready = sv.status_line == "就绪" || sv.status_line == "Ready";
                if !(idle_ready && !self.ota.status_line.is_empty()) {
                    self.ota.status_line = sv.status_line;
                }
                if sv.update_available {
                    self.ota.update_available = true;
                }
            }
            Err(e) => {
                self.ota.last_error = e;
            }
        }
        self.ota.last_poll = Instant::now();
    }

    /// Host control → typed outcome → re-probe on success (mature OS linkage).
    fn apply_outcome(&mut self, outcome: ApplyOutcome) {
        // Always re-probe after attempt so widgets snap to host truth (esp. failed volume).
        self.refresh_page();
        let summary = self.page_summary();
        self.panels.action_ok = outcome.is_success();
        // Success: no banner (state is the proof). Failure: show honest error only.
        if outcome.is_success() {
            self.panels.action_msg.clear();
        } else {
            self.panels.action_msg = linkage_status_line(&outcome, None);
        }
        let _ = summary;
    }

    fn apply_msg(&mut self, r: Result<String, String>) {
        self.apply_outcome(ApplyOutcome::from_result(r));
    }

    fn page_summary(&self) -> Option<String> {
        match self.page {
            Page::Network => self
                .panels
                .network
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::Bluetooth => self
                .panels
                .bluetooth
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::Display => self
                .panels
                .display
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::Sound => self
                .panels
                .sound
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::Power => self
                .panels
                .power
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::Appearance => self
                .panels
                .appearance
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::DateTime => self
                .panels
                .datetime
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::Region => self
                .panels
                .locale
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::InputMethod => self
                .panels
                .input_method
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::KeyboardMouse => {
                let k = self
                    .panels
                    .keyboard
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .map(|s| s.summary.as_str())
                    .unwrap_or("?");
                let p = self
                    .panels
                    .pointer
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .map(|s| s.summary.as_str())
                    .unwrap_or("?");
                Some(format!("{k} · {p}"))
            }
            Page::Users => self
                .panels
                .users
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.summary.clone()),
            Page::About => Some(format!("{} · {}", self.hostname, self.host_version)),
            Page::SystemUpdate => Some(self.ota.status_line.clone()),
        }
    }

    fn jump_to(&mut self, id: SettingsPageId) {
        self.page = Page::from_id(id);
        self.panels.action_msg.clear();
        self.panels.action_ok = false;
        self.search_query.clear();
    }

    fn ui_related(&mut self, ui: &mut egui::Ui) {
        let rel: Vec<_> = related_pages(self.page.to_id()).to_vec();
        if rel.is_empty() {
            return;
        }
        ui.add_space(16.0);
        theme::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(theme::section_title(t(self.ui_lang, "related")));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                for id in rel {
                    let label = t_page_title(self.ui_lang, id.as_str());
                    if theme::related_chip(ui, label).clicked() {
                        self.jump_to(id);
                    }
                    ui.add_space(6.0);
                }
            });
        });
    }
}

impl eframe::App for SettingsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(mode) = self.pending_chrome.take() {
            self.apply_chrome(ctx, mode);
        }
        if self.page == Page::SystemUpdate && self.ota.last_poll.elapsed() > Duration::from_secs(2) {
            self.poll_ota_status();
        }
        self.ensure_loaded();
        // external/host appearance may have changed after probe
        if self.page == Page::Appearance {
            self.sync_chrome_from_appearance(ctx);
        }

        let tok_shell = theme::shell();
        let tok_border = theme::tokens_for(self.chrome_mode).border_soft;
        let tok_canvas = theme::canvas();

        // Sidebar
        egui::SidePanel::left("nav")
            .exact_width(SIDEBAR_W)
            .frame(
                egui::Frame::none()
                    .fill(tok_shell)
                    .stroke(egui::Stroke::new(1.0, tok_border))
                    .inner_margin(egui::Margin::symmetric(14.0, 16.0)),
            )
            .show(ctx, |ui| {
                let lang = self.ui_lang;
                theme::brand_mark(ui, t(lang, "brand_sub"));
                ui.add_space(12.0);
                // P1: persistent search (Win11 / macOS / GNOME)
                ui.add(
                    egui::TextEdit::singleline(&mut self.search_query)
                        .desired_width(ui.available_width())
                        .hint_text(t(lang, "search_hint"))
                        .frame(true),
                );
                if !self.search_query.trim().is_empty() {
                    ui.add_space(6.0);
                    let hits = search_settings(&self.search_query);
                    egui::ScrollArea::vertical()
                        .max_height(160.0)
                        .show(ui, |ui| {
                            if hits.is_empty() {
                                ui.label(theme::dim(if lang == UiLang::En {
                                    "No matches"
                                } else {
                                    "无匹配项"
                                }));
                            } else {
                                for h in hits.iter().take(8) {
                                    let page_title = t_page_title(lang, h.page.as_str());
                                    let label = if h.control_id.is_empty() {
                                        page_title.to_string()
                                    } else {
                                        format!("{} · {}", page_title, h.title_zh)
                                    };
                                    if theme::nav_item(ui, "⌕", &label, false).clicked() {
                                        self.jump_to(h.page);
                                    }
                                }
                            }
                        });
                    ui.add_space(6.0);
                }
                ui.separator();
                ui.add_space(8.0);

                let mut last_group = "";
                for p in Page::all() {
                    let g = p.nav_group(lang);
                    if g != last_group {
                        theme::group_label(ui, g);
                        last_group = g;
                    }
                    let selected = self.page == *p;
                    if theme::nav_item(ui, p.icon(), p.title(lang), selected).clicked() {
                        self.page = *p;
                        self.panels.action_msg.clear();
                        self.panels.action_ok = false;
                        self.search_query.clear();
                    }
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(lang, "footer")));
                    ui.label(theme::muted("AgentNet"));
                });
            });

        // Content
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(tok_canvas)
                    .inner_margin(egui::Margin::symmetric(28.0, 22.0)),
            )
            .show(ctx, |ui| {
                let lang = self.ui_lang;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(theme::title_text(self.page.title(lang)));
                        ui.label(theme::muted(self.page.subtitle(lang)));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::secondary_button(ui, t(lang, "refresh")).clicked() {
                            self.panels.action_msg.clear();
                            self.panels.action_ok = false;
                            self.refresh_page();
                            self.sync_ui_lang_from_locale();
                        }
                    });
                });
                ui.add_space(16.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.page {
                            Page::SystemUpdate => self.ui_system_update(ui),
                            Page::Network => self.ui_network(ui),
                            Page::Bluetooth => self.ui_bluetooth(ui),
                            Page::Display => self.ui_display(ui),
                            Page::Sound => self.ui_sound(ui),
                            Page::Power => self.ui_power(ui),
                            Page::Appearance => self.ui_appearance(ui),
                            Page::DateTime => self.ui_datetime(ui),
                            Page::Region => self.ui_region(ui),
                            Page::InputMethod => self.ui_input_method(ui),
                            Page::KeyboardMouse => self.ui_keyboard_mouse(ui),
                            Page::Users => self.ui_users(ui),
                            Page::About => self.ui_about(ui),
                        }

                        // related deep-links
                        self.ui_related(ui);

                        // 真联动 = 控件/列表/chrome 状态本身；禁止成功时写「已联动」冒充。
                        // 仅失败或需诚实说明（如需重新登录）时展示横幅。
                        if !self.panels.action_msg.is_empty() && !self.panels.action_ok {
                            ui.add_space(14.0);
                            theme::danger_frame().show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::status_pill(ui, "未生效", false);
                                    ui.label(
                                        egui::RichText::new(&self.panels.action_msg)
                                            .color(theme::text())
                                            .size(13.5),
                                    );
                                });
                            });
                        }
                    });
            });
    }
}

impl SettingsApp {
    fn show_err(&self, ui: &mut egui::Ui, e: &str) {
        let _ = self;
        theme::danger_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                egui::RichText::new("无法连接系统服务")
                    .color(theme::DANGER)
                    .size(14.0)
                    .strong(),
            );
            ui.add_space(6.0);
            ui.label(egui::RichText::new(e).color(theme::text()).size(13.5));
            ui.add_space(6.0);
            ui.label(theme::dim("这是真实后端探测结果，不是占位页。可点右上角「刷新」重试。"));
        });
    }

    fn loading(&self, ui: &mut egui::Ui) {
        let _ = self;
        theme::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(theme::muted("正在读取系统状态…"));
            });
        });
    }

    fn ui_system_update(&mut self, ui: &mut egui::Ui) {
        let lang = self.ui_lang;
        theme::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(theme::section_title(t(lang, "sys_version")));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.ota.update_available {
                        theme::status_pill(ui, t(lang, "update_available"), true);
                    } else {
                        theme::status_pill(ui, t(lang, "up_to_date"), true);
                    }
                });
            });
            ui.add_space(12.0);
            theme::kv_row(ui, t(lang, "current_ver"), &self.ota.current_version);
            if !self.ota.target_version.is_empty() {
                ui.add_space(6.0);
                theme::kv_row(
                    ui,
                    t(lang, "target_ver"),
                    if self.ota.size_label.is_empty() {
                        self.ota.target_version.clone()
                    } else {
                        format!("{} · {}", self.ota.target_version, self.ota.size_label)
                    },
                );
            }
            if !self.ota.notes.is_empty() {
                ui.add_space(12.0);
                ui.label(theme::section_title(if lang == UiLang::En {
                    "Release notes"
                } else {
                    "发行说明"
                }));
                ui.add_space(4.0);
                ui.label(egui::RichText::new(&self.ota.notes).color(theme::text_muted()).size(13.5));
            }
        });

        ui.add_space(14.0);
        theme::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(theme::section_title(t(lang, "actions")));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, t(lang, "check_update")).clicked() && !self.ota.busy {
                    self.ota_check();
                }
                ui.add_space(8.0);
                if theme::primary_button(
                    ui,
                    t(lang, "apply_update"),
                    !self.ota.busy && self.ota.update_available,
                )
                .clicked()
                {
                    self.ota_apply();
                }
            });
            ui.add_space(12.0);
            ui.label(egui::RichText::new(&self.ota.status_line).color(theme::text()).size(14.0));
            if self.ota.progress > 0.0 && self.ota.progress < 1.0 {
                ui.add_space(8.0);
                theme::accent_progress(ui, self.ota.progress);
                ui.label(theme::dim(format!("{:.0}%", self.ota.progress * 100.0)));
            }
            if !self.ota.last_error.is_empty() {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(&self.ota.last_error)
                        .color(theme::DANGER)
                        .size(13.0),
                );
            }
            ui.add_space(12.0);
            ui.label(theme::dim(if lang == UiLang::En {
                "Signed OTA via agentos-updated · not apt / Ubuntu Software Updater"
            } else {
                "由 agentos-updated 执行签名 OTA · 不走 apt / Ubuntu 软件更新"
            }));
        });
    }

    fn ui_network(&mut self, ui: &mut egui::Ui) {
        match self.panels.network.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("网络状态"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, true);
                        });
                    });
                    ui.add_space(12.0);
                    if let Some(w) = st.wifi_enabled {
                        theme::setting_row(ui, "Wi‑Fi", "打开后可扫描并连接无线网络", |ui| {
                            if w {
                                theme::status_pill(ui, "已开启", true);
                                ui.add_space(6.0);
                                if theme::secondary_button(ui, "关闭").clicked() {
                                    self.apply_msg(
                                        set_wifi_enabled(false)
                                            .map(|_| "已关闭 Wi‑Fi".into())
                                            .map_err(|e| e.message),
                                    );
                                }
                            } else {
                                theme::status_pill(ui, "已关闭", false);
                                ui.add_space(6.0);
                                if theme::primary_button(ui, "打开", true).clicked() {
                                    self.apply_msg(
                                        set_wifi_enabled(true)
                                            .map(|_| "已打开 Wi‑Fi".into())
                                            .map_err(|e| e.message),
                                    );
                                }
                            }
                        });
                        ui.add_space(8.0);
                    }
                    if let Some(n) = st.networking_enabled {
                        theme::setting_row(ui, "网络总开关", "关闭后将断开全部网络连接", |ui| {
                            if n {
                                theme::status_pill(ui, "已开启", true);
                                ui.add_space(6.0);
                                if theme::secondary_button(ui, "关闭").clicked() {
                                    self.apply_msg(
                                        set_networking_enabled(false)
                                            .map(|_| "已关闭全部网络".into())
                                            .map_err(|e| e.message),
                                    );
                                }
                            } else {
                                theme::status_pill(ui, "已关闭", false);
                                ui.add_space(6.0);
                                if theme::primary_button(ui, "打开", true).clicked() {
                                    self.apply_msg(
                                        set_networking_enabled(true)
                                            .map(|_| "已打开网络".into())
                                            .map_err(|e| e.message),
                                    );
                                }
                            }
                        });
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("网络设备"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::secondary_button(ui, "扫描 Wi‑Fi").clicked() {
                                match wifi_rescan() {
                                    Ok(()) => {
                                        self.panels.wifi_list =
                                            Some(probe_wifi_list().map_err(|e| e.message));
                                        self.apply_msg(Ok("已扫描附近无线网络".into()));
                                    }
                                    Err(e) => {
                                        self.panels.wifi_list =
                                            Some(probe_wifi_list().map_err(|err| err.message));
                                        self.apply_msg(Err(e.message));
                                    }
                                }
                            }
                        });
                    });
                    ui.add_space(10.0);
                    for d in &st.devices {
                        let shown = device_display_state(st.wifi_enabled, d);
                        let dtype_label = if d.dtype.eq_ignore_ascii_case("wifi")
                            || d.dtype == "802-11-wireless"
                        {
                            "无线"
                        } else if d.dtype.eq_ignore_ascii_case("ethernet") {
                            "有线"
                        } else if d.dtype.eq_ignore_ascii_case("loopback") {
                            "回环"
                        } else {
                            d.dtype.as_str()
                        };
                        theme::card_elevated().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&d.name)
                                        .color(theme::ACCENT)
                                        .size(14.0)
                                        .family(egui::FontFamily::Monospace),
                                );
                                ui.label(theme::muted(dtype_label));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let ok = shown == "已连接";
                                        theme::status_pill(ui, &shown, ok);
                                    },
                                );
                            });
                            if !d.connection.is_empty() && d.connection != "--" {
                                ui.add_space(4.0);
                                ui.label(theme::muted(format!("连接 · {}", d.connection)));
                            }
                        });
                        ui.add_space(8.0);
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("已保存连接"));
                    ui.add_space(8.0);
                    if st.connections.is_empty() {
                        ui.label(theme::muted("暂无已保存的网络连接"));
                    } else {
                        for c in st.connections.iter().take(12) {
                            let name = c.name.clone();
                            let active = !c.device.is_empty() && c.device != "--";
                            let kind = if c.ctype.contains("wireless") || c.ctype == "802-11-wireless"
                            {
                                "无线"
                            } else if c.ctype.contains("ethernet") {
                                "有线"
                            } else {
                                c.ctype.as_str()
                            };
                            theme::setting_row(
                                ui,
                                &name,
                                &format!(
                                    "{} · {}",
                                    kind,
                                    if active { &c.device } else { "未激活" }
                                ),
                                |ui| {
                                    if active {
                                        if theme::secondary_button(ui, "断开").clicked() {
                                            self.apply_msg(
                                                connection_down(&name)
                                                    .map(|_| format!("已断开 {name}"))
                                                    .map_err(|e| e.message),
                                            );
                                        }
                                    } else if theme::primary_button(ui, "连接", true).clicked() {
                                        self.apply_msg(
                                            connection_up(&name)
                                                .map(|_| format!("已连接 {name}"))
                                                .map_err(|e| e.message),
                                        );
                                    }
                                },
                            );
                            ui.add_space(6.0);
                        }
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("附近 Wi‑Fi"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::secondary_button(ui, "重新扫描").clicked() {
                                match wifi_rescan() {
                                    Ok(()) => {
                                        self.panels.wifi_list =
                                            Some(probe_wifi_list().map_err(|e| e.message));
                                        self.apply_msg(Ok("已扫描附近无线网络".into()));
                                    }
                                    Err(e) => {
                                        self.panels.wifi_list =
                                            Some(probe_wifi_list().map_err(|err| err.message));
                                        self.apply_msg(Err(e.message));
                                    }
                                }
                            }
                        });
                    });
                    ui.add_space(8.0);
                    match &self.panels.wifi_list {
                        None => {
                            ui.label(theme::muted("正在读取无线网络列表…"));
                        }
                        Some(Err(e)) => {
                            ui.label(theme::dim(format!("无线列表不可用 · {e}")));
                        }
                        Some(Ok(aps)) if aps.is_empty() => {
                            ui.label(theme::muted(
                                "未发现接入点。若接口显示「未就绪」，请稍后重试扫描。",
                            ));
                        }
                        Some(Ok(aps)) => {
                            for ap in aps.iter().take(10) {
                                let title = if ap.ssid.is_empty() {
                                    "(隐藏 SSID)"
                                } else {
                                    ap.ssid.as_str()
                                };
                                let sub = format!(
                                    "信号 {} · {}",
                                    if ap.signal.is_empty() {
                                        "?"
                                    } else {
                                        ap.signal.as_str()
                                    },
                                    if ap.security.is_empty() {
                                        "开放/未知"
                                    } else {
                                        ap.security.as_str()
                                    }
                                );
                                theme::card_elevated().show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(title)
                                                .color(theme::text())
                                                .size(14.0)
                                                .strong(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ap.in_use {
                                                    theme::status_pill(ui, "使用中", true);
                                                }
                                            },
                                        );
                                    });
                                    ui.label(theme::muted(sub));
                                });
                                ui.add_space(6.0);
                            }
                        }
                    }
                });
            }
        }
    }

    fn ui_bluetooth(&mut self, ui: &mut egui::Ui) {
        match self.panels.bluetooth.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("蓝牙"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, st.powered == Some(true));
                        });
                    });
                    ui.add_space(8.0);
                    theme::kv_row(ui, "后端", &st.backend);
                    ui.add_space(12.0);
                    match st.powered {
                        Some(p) => {
                            let label = if p { "关闭" } else { "打开" };
                            theme::setting_row(ui, "蓝牙电源", "BlueZ / rfkill 适配器开关", |ui| {
                                if theme::primary_button(ui, label, true).clicked() {
                                    let want = !p;
                                    self.apply_msg(
                                        set_bluetooth_powered(want)
                                            .map(|_| format!("蓝牙电源 → {want}"))
                                            .map_err(|e| e.message),
                                    );
                                }
                            });
                        }
                        None => self.show_err(
                            ui,
                            "蓝牙电源状态未知，无法提供开关（后端未返回 Powered）",
                        ),
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("已配对设备"));
                    ui.add_space(10.0);
                    if st.devices.is_empty() {
                        ui.label(theme::muted("暂无设备 · 打开蓝牙后可在此查看配对列表"));
                    } else {
                        for d in &st.devices {
                            theme::card_elevated().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(&d.name).color(theme::text()).size(14.0).strong(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            theme::status_pill(
                                                ui,
                                                if d.connected { "已连接" } else { "已配对" },
                                                d.connected,
                                            );
                                        },
                                    );
                                });
                                ui.label(
                                    egui::RichText::new(&d.address)
                                        .color(theme::text_muted())
                                        .size(12.5)
                                        .family(egui::FontFamily::Monospace),
                                );
                            });
                            ui.add_space(8.0);
                        }
                    }
                });
            }
        }
    }

    fn ui_display(&mut self, ui: &mut egui::Ui) {
        match self.panels.display.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("显示"));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(&st.summary).color(theme::text()).size(14.0));
                    ui.add_space(4.0);
                    theme::kv_row(ui, "后端", &st.backend);
                    ui.add_space(12.0);
                    if theme::primary_button(ui, "切换下一分辨率", true).clicked() {
                        self.apply_msg(
                            cycle_next_mode(&st).map_err(|e| e.message),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(theme::dim("作用于主显示器 · 在可用模式列表中循环"));
                    if let Some(o) = st.outputs.iter().find(|o| o.connected && o.primary).or_else(|| st.outputs.iter().find(|o| o.connected)) {
                        ui.add_space(10.0);
                        ui.label(theme::muted(format!("快速选择 · {}", o.name)));
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            for m in o.modes.iter().take(6) {
                                let selected = *m == o.current_mode;
                                let lab = m.as_str();
                                let resp = if selected {
                                    theme::primary_button(ui, lab, true)
                                } else {
                                    theme::secondary_button(ui, lab)
                                };
                                if resp.clicked() && !selected {
                                    let out_name = o.name.clone();
                                    let mode = m.clone();
                                    self.apply_msg(
                                        set_display_mode(&out_name, &mode)
                                            .map(|_| format!("{out_name} → {mode}"))
                                            .map_err(|e| e.message),
                                    );
                                }
                                ui.add_space(4.0);
                            }
                        });
                    }
                });
                ui.add_space(14.0);
                for o in &st.outputs {
                    theme::card_frame().show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(&o.name)
                                    .color(ACCENT)
                                    .size(15.0)
                                    .strong()
                                    .family(egui::FontFamily::Monospace),
                            );
                            if o.primary {
                                theme::status_pill(ui, "主屏", true);
                            }
                            theme::status_pill(
                                ui,
                                if o.connected { "已连接" } else { "未连接" },
                                o.connected,
                            );
                        });
                        if !o.current_mode.is_empty() {
                            ui.add_space(8.0);
                            theme::kv_row(ui, "当前模式", &o.current_mode);
                        }
                        if !o.modes.is_empty() {
                            ui.add_space(8.0);
                            ui.label(theme::muted(format!("可用 · {}", o.modes.join("  ·  "))));
                        }
                    });
                    ui.add_space(10.0);
                }
            }
        }
    }

    fn ui_sound(&mut self, ui: &mut egui::Ui) {
        match self.panels.sound.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("声音输出"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(
                                ui,
                                if st.muted { "静音" } else { "播放中" },
                                !st.muted,
                            );
                        });
                    });
                    ui.add_space(8.0);
                    theme::kv_row(ui, "后端", &st.backend);
                    theme::kv_row(ui, "输出设备", &st.sink_name);
                    ui.add_space(14.0);
                    ui.label(theme::muted("音量"));
                    ui.add_space(4.0);
                    let resp = ui.add(
                        egui::Slider::new(&mut self.panels.volume_slider, 0.0..=150.0)
                            .show_value(true)
                            .suffix("%"),
                    );
                    if resp.drag_stopped()
                        || (resp.changed() && !ui.input(|i| i.pointer.any_down()))
                    {
                        let v = self.panels.volume_slider.round() as u32;
                        self.apply_msg(
                            set_volume_pct(v)
                                .map(|_| format!("音量 → {v}%"))
                                .map_err(|e| e.message),
                        );
                    }
                    ui.add_space(12.0);
                    let mute_label = if st.muted { "取消静音" } else { "静音" };
                    if theme::secondary_button(ui, mute_label).clicked() {
                        let want = !st.muted;
                        self.apply_msg(
                            set_muted(want)
                                .map(|_| format!("静音 → {want}"))
                                .map_err(|e| e.message),
                        );
                    }
                    ui.add_space(14.0);
                    ui.label(theme::muted("快速音量"));
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for pct in [0u32, 25, 50, 75, 100] {
                            let selected = (st.volume_pct as i32 - pct as i32).unsigned_abs() <= 2;
                            let lab = format!("{pct}%");
                            let resp = if selected {
                                theme::primary_button(ui, &lab, true)
                            } else {
                                theme::secondary_button(ui, &lab)
                            };
                            if resp.clicked() {
                                self.panels.volume_slider = pct as f32;
                                self.apply_msg(
                                    set_volume_pct(pct)
                                        .map(|_| format!("音量 → {pct}%"))
                                        .map_err(|e| e.message),
                                );
                            }
                            ui.add_space(4.0);
                        }
                    });
                });
            }
        }
    }

    fn ui_power(&mut self, ui: &mut egui::Ui) {
        match self.panels.power.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("电源"));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(&st.summary).color(theme::text()).size(15.0).strong());
                    ui.add_space(6.0);
                    theme::kv_row(ui, "后端", &st.backend);
                    if !st.state.is_empty() {
                        theme::kv_row(ui, "状态", &st.state);
                    }
                    if let Some(p) = st.percentage {
                        ui.add_space(12.0);
                        theme::accent_progress(ui, (p as f32 / 100.0).clamp(0.0, 1.0));
                        ui.label(theme::dim(format!("电量 {p}%")));
                    }
                    if let Some(sec) = st.time_to_empty_sec {
                        let mins = sec / 60;
                        theme::kv_row(
                            ui,
                            "预计可用",
                            if mins >= 60 {
                                format!("{} 小时 {} 分", mins / 60, mins % 60)
                            } else {
                                format!("{mins} 分钟")
                            },
                        );
                    }
                    if let Some(ob) = st.on_battery {
                        theme::kv_row(ui, "供电", if ob { "电池" } else { "交流电" });
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("电源操作"));
                    ui.add_space(6.0);
                    ui.label(theme::muted("休眠将使系统进入 suspend（可能需要授权）"));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if theme::secondary_button(ui, "刷新电量").clicked() {
                            self.panels.action_msg.clear();
                            self.refresh_page();
                        }
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, "立即休眠").clicked() {
                            self.apply_msg(
                                suspend_system()
                                    .map(|_| "已请求 suspend".into())
                                    .map_err(|e| e.message),
                            );
                        }
                    });
                });
            }
        }
    }

    fn ui_appearance(&mut self, ui: &mut egui::Ui) {
        match self.panels.appearance.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("外观"));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(&st.summary).color(theme::text()).size(14.0));
                    ui.add_space(14.0);
                    ui.label(theme::muted("外观模式"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        for scheme in [
                            ColorScheme::PreferLight,
                            ColorScheme::Default,
                            ColorScheme::PreferDark,
                        ] {
                            let selected = st.color_scheme == Some(scheme);
                            let label = scheme.label();
                            let resp = if selected {
                                theme::primary_button(ui, label, true)
                            } else {
                                theme::secondary_button(ui, label)
                            };
                            if resp.clicked() {
                                let mode = match scheme_to_chrome_mode(Some(scheme)) {
                                    HostChromeMode::Light => ChromeMode::Light,
                                    HostChromeMode::Dark => ChromeMode::Dark,
                                };
                                match set_color_scheme(scheme) {
                                    Ok(()) => {
                                        // true linkage: host matched + whole-window chrome follows
                                        self.pending_chrome = Some(mode);
                                        self.apply_msg(Ok(format!(
                                            "外观已切换为{}",
                                            scheme.label()
                                        )));
                                    }
                                    Err(e) => self.apply_msg(Err(e.message)),
                                }
                            }
                            ui.add_space(6.0);
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(theme::dim("浅色 / 深色会同步桌面控件主题；未生效时会显示错误。"));
                });
            }
        }
    }

    fn ui_datetime(&mut self, ui: &mut egui::Ui) {
        match self.panels.datetime.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("日期与时间"));
                    ui.add_space(8.0);
                    if !st.local_time.is_empty() {
                        theme::kv_row(ui, "本地时间", &st.local_time);
                    }
                    if !st.universal_time.is_empty() {
                        theme::kv_row(ui, "世界时", &st.universal_time);
                    }
                    let tz_show = if st.time_zone.is_empty() {
                        "未设置".to_string()
                    } else {
                        format!(
                            "{}  ·  {}",
                            timezone_display_name(&st.time_zone),
                            st.time_zone
                        )
                    };
                    theme::kv_row(ui, "时区", tz_show);
                    ui.add_space(12.0);
                    if let Some(n) = st.ntp {
                        theme::setting_row(
                            ui,
                            "自动设置时间",
                            "通过网络同步时间（推荐开启）",
                            |ui| {
                                if n {
                                    theme::status_pill(ui, "已开启", true);
                                    ui.add_space(6.0);
                                    if theme::secondary_button(ui, "关闭").clicked() {
                                        self.apply_msg(
                                            set_ntp(false)
                                                .map(|_| "已关闭自动对时".into())
                                                .map_err(|e| e.message),
                                        );
                                    }
                                } else {
                                    theme::status_pill(ui, "已关闭", false);
                                    ui.add_space(6.0);
                                    if theme::primary_button(ui, "打开", true).clicked() {
                                        self.apply_msg(
                                            set_ntp(true)
                                                .map(|_| "已开启自动对时".into())
                                                .map_err(|e| e.message),
                                        );
                                    }
                                }
                            },
                        );
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("常用时区"));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (tz, chip) in curated_timezones() {
                            let selected = st.time_zone == *tz;
                            let resp = if selected {
                                theme::primary_button(ui, chip, true)
                            } else {
                                theme::secondary_button(ui, chip)
                            };
                            if resp.clicked() && !selected {
                                self.panels.timezone_input = tz.to_string();
                                self.apply_msg(
                                    set_timezone(tz)
                                        .map(|_| {
                                            format!("时区已设为{}", timezone_display_name(tz))
                                        })
                                        .map_err(|e| e.message),
                                );
                            }
                            ui.add_space(4.0);
                        }
                    });
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("自定义时区"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.panels.timezone_input)
                                .desired_width(280.0)
                                .hint_text("Asia/Shanghai"),
                        );
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, "应用").clicked() {
                            let tz = self.panels.timezone_input.trim().to_string();
                            self.apply_msg(
                                set_timezone(&tz)
                                    .map(|_| format!("时区已设为{}", timezone_display_name(&tz)))
                                    .map_err(|e| e.message),
                            );
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(theme::dim(
                        "可填写标准时区名（如 Asia/Shanghai）。失败时会提示未生效。",
                    ));
                });
            }
        }
    }

    fn ui_region(&mut self, ui: &mut egui::Ui) {
        match self.panels.locale.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("语言与区域"));
                    ui.add_space(8.0);
                    if !st.system_locale.is_empty() {
                        theme::kv_row(
                            ui,
                            "系统语言",
                            format!(
                                "{}  ·  {}",
                                locale_display_name(&st.system_locale),
                                st.system_locale
                            ),
                        );
                    }
                    if !st.lang_env.is_empty() && st.lang_env != st.system_locale {
                        theme::kv_row(
                            ui,
                            "当前会话",
                            format!(
                                "{}  ·  {}",
                                locale_display_name(&st.lang_env),
                                st.lang_env
                            ),
                        );
                    }
                    if !st.x11_layout.is_empty() {
                        theme::kv_row(
                            ui,
                            "键盘布局",
                            format!(
                                "{}  ·  {}",
                                layout_display_name(&st.x11_layout),
                                if st.x11_layout == "(unset)" {
                                    "未设置".to_string()
                                } else {
                                    st.x11_layout.clone()
                                }
                            ),
                        );
                    }
                    if let Some(note) = locale_session_note(&st.system_locale, &st.lang_env) {
                        ui.add_space(10.0);
                        ui.label(theme::dim(note));
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("系统语言"));
                    ui.add_space(6.0);
                    ui.label(theme::dim(
                        "更改系统语言后，完整界面可能需要注销重新登录。",
                    ));
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        let choices: Vec<String> = if self.panels.locale_choices.is_empty() {
                            curated_locales().iter().map(|s| (*s).to_string()).collect()
                        } else {
                            self.panels.locale_choices.iter().take(12).cloned().collect()
                        };
                        for loc in choices {
                            let selected = st.system_locale == loc;
                            let label = locale_display_name(&loc);
                            let resp = if selected {
                                theme::primary_button(ui, &label, true)
                            } else {
                                theme::secondary_button(ui, &label)
                            };
                            if resp.clicked() && !selected {
                                self.panels.locale_input = loc.clone();
                                match set_system_locale(&loc) {
                                    Ok(()) => {
                                        // Settings chrome follows immediately; shell needs re-login.
                                        self.ui_lang = ui_lang_from_session(&loc, &loc, "");
                                        self.apply_msg(Ok(t(
                                            self.ui_lang,
                                            "lang_applied_reopen",
                                        )
                                        .to_string()));
                                    }
                                    Err(e) => self.apply_msg(Err(e.message)),
                                }
                            }
                            ui.add_space(4.0);
                        }
                    });
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("键盘布局"));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for layout in ["cn", "us", "jp", "kr", "gb"] {
                            let selected = st.x11_layout == layout
                                || st.x11_layout.starts_with(&format!("{layout},"));
                            let label = layout_display_name(layout);
                            let resp = if selected {
                                theme::primary_button(ui, &label, true)
                            } else {
                                theme::secondary_button(ui, &label)
                            };
                            if resp.clicked() && !selected {
                                self.apply_msg(
                                    set_x11_layout(layout)
                                        .map(|_| {
                                            format!("键盘布局已设为{}", layout_display_name(layout))
                                        })
                                        .map_err(|e| e.message),
                                );
                            }
                            ui.add_space(4.0);
                        }
                    });
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("其他语言代码"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.panels.locale_input)
                                .desired_width(280.0)
                                .hint_text("zh_CN.UTF-8"),
                        );
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, t(self.ui_lang, "apply")).clicked() {
                            let loc = self.panels.locale_input.trim().to_string();
                            match set_system_locale(&loc) {
                                Ok(()) => {
                                    self.ui_lang = ui_lang_from_session(&loc, &loc, "");
                                    self.apply_msg(Ok(t(self.ui_lang, "lang_applied_reopen")
                                        .to_string()));
                                }
                                Err(e) => self.apply_msg(Err(e.message)),
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(theme::dim(
                        "高级选项。通常需要管理员权限；失败会显示未生效。",
                    ));
                });
            }
        }
    }

    fn ui_input_method(&mut self, ui: &mut egui::Ui) {
        match self.panels.input_method.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("输入法"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, !st.sources.is_empty());
                        });
                    });
                    ui.add_space(8.0);
                    ui.label(theme::dim("切换后立即生效；失败会显示未生效。"));
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("输入源"));
                    ui.add_space(10.0);
                    if st.sources.is_empty() {
                        ui.label(theme::muted("无已配置输入源"));
                    } else {
                        for (idx, src) in st.sources.iter().enumerate() {
                            let active = st.current_index == Some(idx);
                            let title = src.label();
                            let helper = if active {
                                "当前使用中"
                            } else {
                                "点击切换为此输入源"
                            };
                            theme::setting_row(ui, &title, helper, |ui| {
                                if active {
                                    theme::status_pill(ui, "当前", true);
                                } else if theme::primary_button(ui, "切换", true).clicked() {
                                    self.apply_msg(
                                        set_current_input_source(idx)
                                            .map(|_| format!("已切换到{title}"))
                                            .map_err(|e| e.message),
                                    );
                                }
                            });
                            ui.add_space(8.0);
                        }
                    }
                });
            }
        }
    }

    fn ui_keyboard_mouse(&mut self, ui: &mut egui::Ui) {
        // Keyboard card
        match self.panels.keyboard.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("键盘"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, true);
                        });
                    });
                    ui.add_space(8.0);
                    if let Some(i) = st.repeat_interval_ms {
                        theme::kv_row(ui, "重复间隔", format!("{i} ms"));
                    }
                    if let Some(d) = st.delay_ms {
                        theme::kv_row(ui, "首次延迟", format!("{d} ms"));
                    }
                    ui.add_space(12.0);
                    ui.label(theme::muted("重复间隔预设"));
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for ms in [20u32, 30, 40, 50, 80] {
                            let selected = st.repeat_interval_ms == Some(ms);
                            let lab = format!("{ms} ms");
                            let resp = if selected {
                                theme::primary_button(ui, &lab, true)
                            } else {
                                theme::secondary_button(ui, &lab)
                            };
                            if resp.clicked() && !selected {
                                self.apply_msg(
                                    set_keyboard_repeat_interval(ms)
                                        .map(|_| format!("重复间隔 → {ms} ms"))
                                        .map_err(|e| e.message),
                                );
                            }
                            ui.add_space(4.0);
                        }
                    });
                    ui.add_space(12.0);
                    ui.label(theme::muted("首次延迟预设"));
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for ms in [200u32, 300, 500, 750, 1000] {
                            let selected = st.delay_ms == Some(ms);
                            let lab = format!("{ms} ms");
                            let resp = if selected {
                                theme::primary_button(ui, &lab, true)
                            } else {
                                theme::secondary_button(ui, &lab)
                            };
                            if resp.clicked() && !selected {
                                self.apply_msg(
                                    set_keyboard_delay(ms)
                                        .map(|_| format!("延迟 → {ms} ms"))
                                        .map_err(|e| e.message),
                                );
                            }
                            ui.add_space(4.0);
                        }
                    });
                });
            }
        }

        ui.add_space(14.0);

        match self.panels.pointer.clone() {
            None => {}
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title("鼠标与触控板"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, true);
                        });
                    });
                    ui.add_space(8.0);
                    ui.add_space(4.0);
                    if let Some(n) = st.natural_scroll {
                        let label = if n { "关闭" } else { "打开" };
                        theme::setting_row(
                            ui,
                            "自然滚动",
                            "内容方向随手指/滚轮（macOS 风格）",
                            |ui| {
                                if theme::primary_button(ui, label, true).clicked() {
                                    let want = !n;
                                    self.apply_msg(
                                        set_natural_scroll(want)
                                            .map(|_| format!("自然滚动 → {want}"))
                                            .map_err(|e| e.message),
                                    );
                                }
                            },
                        );
                        ui.add_space(8.0);
                    }
                    if st.tap_to_click.is_some() {
                        let t = st.tap_to_click.unwrap();
                        let label = if t { "关闭" } else { "打开" };
                        theme::setting_row(ui, "轻触点击", "触控板轻点即点击", |ui| {
                            if theme::secondary_button(ui, label).clicked() {
                                let want = !t;
                                self.apply_msg(
                                    set_tap_to_click(want)
                                        .map(|_| format!("轻触点击 → {want}"))
                                        .map_err(|e| e.message),
                                );
                            }
                        });
                        ui.add_space(8.0);
                    }
                    ui.label(theme::muted("指针速度"));
                    ui.add_space(4.0);
                    let resp = ui.add(
                        egui::Slider::new(&mut self.panels.pointer_speed_slider, -1.0..=1.0)
                            .show_value(true)
                            .fixed_decimals(2),
                    );
                    if resp.drag_stopped()
                        || (resp.changed() && !ui.input(|i| i.pointer.any_down()))
                    {
                        let v = self.panels.pointer_speed_slider;
                        self.apply_msg(
                            set_pointer_speed(v)
                                .map(|_| format!("指针速度 → {v:.2}"))
                                .map_err(|e| e.message),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(theme::dim("向左更慢，向右更快。"));
                });
            }
        }
    }

    fn ui_users(&mut self, ui: &mut egui::Ui) {
        match self.panels.users.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("当前会话"));
                    ui.add_space(8.0);
                    theme::kv_row(
                        ui,
                        "用户",
                        format!("{}  (uid {})", st.current_user, st.current_uid),
                    );
                    theme::kv_row(ui, "后端", &st.backend);
                    theme::kv_row(
                        ui,
                        "AccountsService",
                        if st.accounts_service {
                            "可用"
                        } else {
                            "未检测到"
                        },
                    );
                    ui.add_space(12.0);
                    if theme::secondary_button(ui, "修改密码 (passwd)").clicked() {
                        self.apply_msg(
                            request_password_change().map_err(|e| e.message),
                        );
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title("本机登录用户"));
                    ui.add_space(10.0);
                    for u in &st.human_users {
                        theme::card_elevated().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&u.name)
                                        .color(theme::text())
                                        .size(14.0)
                                        .strong(),
                                );
                                ui.label(theme::muted(format!("uid {}", u.uid)));
                            });
                            ui.label(
                                egui::RichText::new(format!("{}  ·  {}", u.home, u.shell))
                                    .color(theme::text_muted())
                                    .size(12.5)
                                    .family(egui::FontFamily::Monospace),
                            );
                        });
                        ui.add_space(8.0);
                    }
                });
            }
        }
    }

    fn ui_about(&mut self, ui: &mut egui::Ui) {
        theme::card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                // large brand block
                let (rect, _) = ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, egui::Rounding::same(14.0), theme::tokens_for(self.chrome_mode).field);
                ui.painter().rect_stroke(
                    rect,
                    egui::Rounding::same(14.0),
                    egui::Stroke::new(1.0, theme::tokens_for(self.chrome_mode).border),
                );
                let c = rect.center();
                ui.painter()
                    .circle_stroke(c, 12.0, egui::Stroke::new(2.5, ACCENT));
                ui.painter()
                    .circle_filled(egui::pos2(c.x + 3.0, c.y - 2.0), 3.5, ACCENT);
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("AgentOS X")
                            .color(theme::text())
                            .size(22.0)
                            .strong(),
                    );
                    ui.label(theme::muted("自己的系统 · 自己的升级 · 自己的设置"));
                });
            });
            ui.add_space(18.0);
            theme::kv_row(ui, "主机名", &self.hostname);
            ui.add_space(6.0);
            theme::kv_row(ui, "系统版本", &self.host_version);
            ui.add_space(6.0);
            theme::kv_row(ui, "内核", &self.kernel);
            ui.add_space(16.0);
            ui.label(theme::dim(
                "产品设置入口为自研 AgentOS Settings · 不再改造 GNOME/Ubuntu 控制中心",
            ));
            ui.add_space(4.0);
            ui.label(theme::dim(
                "品牌主色 #3DF59A · 画布 #0C0B0A · AgentNet Brand System",
            ));
        });
    }
}

fn read_host_version() -> String {
    let paths = [
        "/etc/agentos-version",
        "/opt/agentx/runtime.version",
        "/opt/agentx/version",
    ];
    let mut pairs: Vec<(String, String)> = Vec::new();
    for p in paths {
        if let Ok(s) = std::fs::read_to_string(p) {
            pairs.push((p.to_string(), s));
        }
    }
    let refs: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    pick_version_from_stamps(&refs)
}

fn read_hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            host::run_cmd("hostname", &[])
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "localhost".into())
}

fn read_kernel() -> String {
    host::run_cmd("uname", &["-sr"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

fn dbus_check() -> Result<Value, String> {
    dbus_call_string("Check")
}

fn dbus_download() -> Result<(), String> {
    let _ = dbus_call_raw("Download")?;
    Ok(())
}

fn dbus_get_status() -> Result<Value, String> {
    dbus_call_string("GetStatus")
}

fn dbus_call_string(method: &str) -> Result<Value, String> {
    let out = dbus_call_raw(method)?;
    let json_str = extract_gdbus_string(&out).ok_or_else(|| {
        format!(
            "无法解析 D-Bus 响应（agentos-updated 是否在运行？）: {}",
            truncate(&out, 160)
        )
    })?;
    serde_json::from_str(&json_str).map_err(|e| format!("JSON 解析失败: {e}"))
}

fn dbus_call_raw(method: &str) -> Result<String, String> {
    if host::which("gdbus").is_none() && host::which("busctl").is_none() {
        return Err("系统缺少 gdbus/busctl".into());
    }
    if host::which("gdbus").is_some() {
        let mut cmd = Command::new("gdbus");
        cmd.args([
            "call",
            "--system",
            "--dest",
            "cloud.aiagentnet.UpdateManager",
            "--object-path",
            "/cloud/aiagentnet/UpdateManager",
            "--method",
            &format!("cloud.aiagentnet.UpdateManager.{method}"),
        ]);
        if method == "Check" || method == "Download" || method == "Install" {
            cmd.arg("");
        }
        let output = cmd.output().map_err(|e| format!("gdbus 执行失败: {e}"))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            let out = String::from_utf8_lossy(&output.stdout);
            return Err(if !err.trim().is_empty() {
                err.trim().to_string()
            } else {
                out.trim().to_string()
            });
        }
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }
    let mut cmd = Command::new("busctl");
    cmd.args([
        "--system",
        "call",
        "cloud.aiagentnet.UpdateManager",
        "/cloud/aiagentnet/UpdateManager",
        "cloud.aiagentnet.UpdateManager",
        method,
    ]);
    if method == "Check" || method == "Download" || method == "Install" {
        cmd.args(["s", ""]);
    }
    let output = cmd.output().map_err(|e| format!("busctl 执行失败: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}

#[cfg(test)]
mod include_now_tests {
    use super::{Page, UiLang};

    #[test]
    fn include_now_sidebar_ids_match_ia() {
        let ids: Vec<&str> = Page::all().iter().map(|p| p.id()).collect();
        assert_eq!(
            ids,
            vec![
                "system_update",
                "network",
                "bluetooth",
                "display",
                "sound",
                "power",
                "appearance",
                "datetime",
                "region",
                "input_method",
                "keyboard_mouse",
                "users",
                "about",
            ]
        );
        assert_eq!(Page::all().len(), 13);
    }

    #[test]
    fn titles_follow_ui_lang_zh_and_en() {
        assert_eq!(Page::Bluetooth.title(UiLang::Zh), "蓝牙");
        assert_eq!(Page::Bluetooth.title(UiLang::En), "Bluetooth");
        assert_eq!(Page::Appearance.title(UiLang::Zh), "外观");
        assert_eq!(Page::Appearance.title(UiLang::En), "Appearance");
        assert_eq!(Page::DateTime.title(UiLang::Zh), "日期与时间");
        assert_eq!(Page::DateTime.title(UiLang::En), "Date & Time");
        assert_eq!(Page::Region.title(UiLang::Zh), "语言与区域");
        assert_eq!(Page::Region.title(UiLang::En), "Language & Region");
        assert_eq!(Page::InputMethod.nav_group(UiLang::Zh), "语言与输入");
        assert_eq!(Page::InputMethod.nav_group(UiLang::En), "Language & input");
        assert_eq!(Page::KeyboardMouse.nav_group(UiLang::En), "Language & input");
    }
}
