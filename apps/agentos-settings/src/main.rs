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
mod ui_icons;
mod ui_kit;

use eframe::egui;
use host::{
    connection_down, connection_up, curated_locales, curated_timezones, cycle_next_mode,
    device_display_state, is_product_network_device, list_system_locales,
    locale_session_note, probe_appearance, probe_bluetooth, probe_datetime,
    probe_display, probe_input_method, probe_keyboard, probe_locale, probe_network, probe_pointer,
    probe_power, probe_sound, probe_users, probe_wifi_list, request_password_change,
    scheme_to_chrome_mode, set_bluetooth_powered, set_color_scheme, set_current_input_source,
    set_display_mode, set_keyboard_delay, set_keyboard_repeat_interval, set_muted, set_natural_scroll,
    request_session_relogin_for_locale, set_networking_enabled, set_ntp, set_pointer_speed,
    set_system_locale, set_tap_to_click,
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
use i18n::{
    t, t_layout_name, t_locale_name, t_nav_group, t_page_subtitle, t_page_title,
    ui_lang_from_session, UiLang,
};
use linkage::{
    clear_action_feedback, linkage_status_line, should_show_failure_banner, ApplyOutcome,
};
use search_index::{related_pages, search_settings, SettingsPageId};
use theme::{ChromeMode, SIDEBAR_W, ACCENT};
use serde_json::Value;
use std::process::Command;
use std::time::{Duration, Instant};

fn read_user_environment_d_lang() -> (String, String) {
    // Product projection written by set_system_locale — survives login better than
    // a single process env when Settings is launched oddly.
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return (String::new(), String::new());
    }
    let path = std::path::PathBuf::from(home)
        .join(".config/environment.d/00-agentos-locale.conf");
    let Ok(body) = std::fs::read_to_string(path) else {
        return (String::new(), String::new());
    };
    let mut lang = String::new();
    let mut language = String::new();
    for line in body.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("LANG=") {
            lang = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("LANGUAGE=") {
            language = v.trim().to_string();
        }
    }
    (lang, language)
}

fn detect_ui_lang() -> UiLang {
    // Running Settings chrome MUST match the desktop the user sees.
    //
    // Strict order (hybrid killer):
    //   1) process LANGUAGE / LANG — what gnome-session actually gave this process
    //   2) system localectl — product truth on disk
    //   3) environment.d — next-login intent only when process+system are empty
    //
    // Never prefer environment.d while system is zh_CN and shell is zh: that
    // produced EN Settings on a Chinese top bar (skeptic hybrid).
    let process_language = std::env::var("LANGUAGE").unwrap_or_default();
    let process_lang = std::env::var("LANG").unwrap_or_default();
    let sys = match probe_locale() {
        Ok(st) => st.system_locale,
        Err(_) => String::new(),
    };
    let (ed_lang, ed_language) = read_user_environment_d_lang();

    if !process_language.is_empty() || !process_lang.is_empty() {
        return ui_lang_from_session(&sys, &process_lang, &process_language);
    }
    if !sys.is_empty() {
        // No process env: follow system product truth, not a stale env.d intent.
        return ui_lang_from_session(&sys, &sys, "");
    }
    ui_lang_from_session(&sys, &ed_lang, &ed_language)
}

fn main() -> eframe::Result<()> {
    let initial_lang = detect_ui_lang();
    let window_title = t(initial_lang, "app_title");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([960.0, 640.0])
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

/// Sidebar pages = IA 2.0（M1）：系统总览为默认门面页，分组重排。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Overview,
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
}

impl Page {
    fn id(self) -> &'static str {
        match self {
            Page::Overview => "overview",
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
        }
    }

    fn title(self, lang: UiLang) -> &'static str {
        t_page_title(lang, self.id())
    }

    fn all() -> &'static [Page] {
        &[
            Page::Overview,
            Page::SystemUpdate,
            Page::Network,
            Page::Bluetooth,
            Page::Display,
            Page::Sound,
            Page::Power,
            Page::KeyboardMouse,
            Page::Appearance,
            Page::Region,
            Page::InputMethod,
            Page::DateTime,
            Page::Users,
        ]
    }

    /// 侧栏矢量图标（自绘图标库，零外部资产 — kent 自有化铁律 2026-08-03）。
    fn icon(self) -> ui_icons::Icon {
        match self {
            Page::Overview => ui_icons::Icon::Overview,
            Page::SystemUpdate => ui_icons::Icon::SystemUpdate,
            Page::Network => ui_icons::Icon::Wifi,
            Page::Bluetooth => ui_icons::Icon::Bluetooth,
            Page::Display => ui_icons::Icon::Display,
            Page::Sound => ui_icons::Icon::Sound,
            Page::Power => ui_icons::Icon::Power,
            Page::Appearance => ui_icons::Icon::Appearance,
            Page::DateTime => ui_icons::Icon::Clock,
            Page::Region => ui_icons::Icon::Globe,
            Page::InputMethod => ui_icons::Icon::InputMethod,
            Page::KeyboardMouse => ui_icons::Icon::Keyboard,
            Page::Users => ui_icons::Icon::User,
        }
    }

    fn subtitle(self, lang: UiLang) -> &'static str {
        t_page_subtitle(lang, self.id())
    }

    fn nav_group_key(self) -> &'static str {
        match self {
            Page::Overview | Page::SystemUpdate => "system",
            Page::Network | Page::Bluetooth => "network",
            Page::Display | Page::Sound | Page::Power | Page::KeyboardMouse => "devices",
            Page::Appearance => "personal",
            Page::Region | Page::InputMethod | Page::DateTime => "lang_time",
            Page::Users => "account",
        }
    }

    fn nav_group(self, lang: UiLang) -> &'static str {
        t_nav_group(lang, self.nav_group_key())
    }

    fn to_id(self) -> SettingsPageId {
        match self {
            Page::Overview => SettingsPageId::Overview,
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
        }
    }

    fn from_id(id: SettingsPageId) -> Self {
        match id {
            SettingsPageId::Overview => Page::Overview,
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
    sysinfo: Option<Result<host::SysInfo, String>>,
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
            sysinfo: None,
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
            page: Page::Overview,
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
        // Match the *running* session (same rules as detect_ui_lang).
        self.ui_lang = detect_ui_lang();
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
            Page::Overview => {
                self.host_version = read_host_version();
                self.hostname = read_hostname();
                self.kernel = read_kernel();
                self.panels.sysinfo = Some(host::probe_sysinfo().map_err(|e| e.message));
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
            Page::Overview => self.panels.sysinfo.is_none(),
            Page::SystemUpdate => false,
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
                self.ota.last_error.clear();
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
            Page::Overview => Some(format!("{} · {}", self.hostname, self.host_version)),
            Page::SystemUpdate => Some(self.ota.status_line.clone()),
        }
    }

    fn jump_to(&mut self, id: SettingsPageId) {
        self.page = Page::from_id(id);
        let (msg, ok) = clear_action_feedback();
        self.panels.action_msg = msg;
        self.panels.action_ok = ok;
        // Drop stale probe Err so page switch does not flash previous page errors.
        self.clear_page_probe_slots();
        self.search_query.clear();
    }

    /// Clear cached probes so ensure_loaded re-probes the new page cleanly.
    fn clear_page_probe_slots(&mut self) {
        self.panels.network = None;
        self.panels.wifi_list = None;
        self.panels.bluetooth = None;
        self.panels.display = None;
        self.panels.sound = None;
        self.panels.power = None;
        self.panels.appearance = None;
        self.panels.datetime = None;
        self.panels.locale = None;
        self.panels.input_method = None;
        self.panels.keyboard = None;
        self.panels.pointer = None;
        self.panels.users = None;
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
        // Back off polling when last call failed (avoid UI stall storm while daemon is down).
        let ota_poll_every = if self.ota.last_error.is_empty() {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(8)
        };
        if self.page == Page::SystemUpdate && self.ota.last_poll.elapsed() > ota_poll_every {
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
                // P1: persistent search (Win11 / macOS / GNOME) — ui_kit 组件化
                ui_kit::search_field(ui, &mut self.search_query, t(lang, "search_hint"));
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
                                    if theme::nav_item(ui, ui_icons::Icon::Search, &label, false).clicked() {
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
                        // Same path as jump_to: clear sticky failure + probe slots
                        self.jump_to(p.to_id());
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
                let page_title = self.page.title(lang);
                let page_subtitle = self.page.subtitle(lang);
                let refresh_label = t(lang, "refresh");
                ui_kit::page_header(ui, page_title, page_subtitle, |ui| {
                    if theme::secondary_button(ui, refresh_label).clicked() {
                        self.panels.action_msg.clear();
                        self.panels.action_ok = false;
                        self.refresh_page();
                        self.sync_ui_lang_from_locale();
                    }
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
                            Page::Overview => self.ui_overview(ui),
                        }

                        // related deep-links
                        self.ui_related(ui);

                        // 真联动 = 控件/列表/chrome 状态本身；禁止成功时写「已联动」冒充。
                        // 仅诚实失败时展示底部横幅（成功切换/导航不得残留「未生效」垃圾条）。
                        if should_show_failure_banner(
                            &self.panels.action_msg,
                            self.panels.action_ok,
                        ) {
                            ui.add_space(14.0);
                            theme::danger_frame().show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::status_pill(ui, t(self.ui_lang, "not_applied"), false);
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
        let L = self.ui_lang;
        theme::danger_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                egui::RichText::new(t(L, "service_unavailable"))
                    .color(theme::DANGER)
                    .size(14.0)
                    .strong(),
            );
            ui.add_space(6.0);
            ui.label(egui::RichText::new(e).color(theme::text()).size(13.5));
            ui.add_space(6.0);
            ui.label(theme::dim(t(L, "service_unavailable_hint")));
        });
    }

    fn loading(&self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        theme::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(theme::muted(t(L, "loading_status")));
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
        let L = self.ui_lang;
        match self.panels.network.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title(t(L, "net_status")));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, true);
                        });
                    });
                    ui.add_space(12.0);
                    if let Some(w) = st.wifi_enabled {
                        theme::setting_row(ui, t(L, "wifi_row"), t(L, "wifi_hint"), |ui| {
                            if w {
                                theme::status_pill(ui, t(L, "on"), true);
                                ui.add_space(6.0);
                                if theme::secondary_button(ui, t(L, "close")).clicked() {
                                    self.apply_msg(
                                        set_wifi_enabled(false)
                                            .map(|_| {
                                                if L == UiLang::En {
                                                    "Wi‑Fi turned off".into()
                                                } else {
                                                    "已关闭 Wi‑Fi".into()
                                                }
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            } else {
                                theme::status_pill(ui, t(L, "off"), false);
                                ui.add_space(6.0);
                                if theme::primary_button(ui, t(L, "open"), true).clicked() {
                                    self.apply_msg(
                                        set_wifi_enabled(true)
                                            .map(|_| {
                                                if L == UiLang::En {
                                                    "Wi‑Fi turned on".into()
                                                } else {
                                                    "已打开 Wi‑Fi".into()
                                                }
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            }
                        });
                        ui.add_space(8.0);
                    }
                    if let Some(n) = st.networking_enabled {
                        theme::setting_row(ui, t(L, "net_master"), t(L, "net_master_hint"), |ui| {
                            if n {
                                theme::status_pill(ui, t(L, "on"), true);
                                ui.add_space(6.0);
                                if theme::secondary_button(ui, t(L, "close")).clicked() {
                                    self.apply_msg(
                                        set_networking_enabled(false)
                                            .map(|_| {
                                                if L == UiLang::En {
                                                    "Networking off".into()
                                                } else {
                                                    "已关闭全部网络".into()
                                                }
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            } else {
                                theme::status_pill(ui, t(L, "off"), false);
                                ui.add_space(6.0);
                                if theme::primary_button(ui, t(L, "open"), true).clicked() {
                                    self.apply_msg(
                                        set_networking_enabled(true)
                                            .map(|_| {
                                                if L == UiLang::En {
                                                    "Networking on".into()
                                                } else {
                                                    "已打开网络".into()
                                                }
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            }
                        });
                    }
                });
                // Nearby Wi‑Fi first (product): must be above fold — lo/p2p device
                // rows previously pushed this section out of a 720p window.
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title(t(L, "nearby_wifi")));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::secondary_button(ui, t(L, "scan_wifi")).clicked() {
                                match wifi_rescan() {
                                    Ok(()) => {
                                        self.panels.wifi_list =
                                            Some(probe_wifi_list().map_err(|e| e.message));
                                        self.apply_msg(Ok(t(L, "wifi_scan_ok").into()));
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
                            ui.label(theme::muted(t(L, "wifi_reading")));
                        }
                        Some(Err(e)) => {
                            let prefix = if L == UiLang::En {
                                "Wi‑Fi list unavailable"
                            } else {
                                "无线列表不可用"
                            };
                            ui.label(theme::dim(format!("{prefix} · {e}")));
                        }
                        Some(Ok(aps)) if aps.is_empty() => {
                            ui.label(theme::muted(t(L, "wifi_empty")));
                        }
                        Some(Ok(aps)) => {
                            for ap in aps.iter().take(10) {
                                let title = if ap.ssid.is_empty() {
                                    "(隐藏 SSID)"
                                } else {
                                    ap.ssid.as_str()
                                };
                                let sub = if L == UiLang::En {
                                    format!(
                                        "Signal {} · {}",
                                        if ap.signal.is_empty() {
                                            "?"
                                        } else {
                                            ap.signal.as_str()
                                        },
                                        if ap.security.is_empty() {
                                            "Open/unknown"
                                        } else {
                                            ap.security.as_str()
                                        }
                                    )
                                } else {
                                    format!(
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
                                    )
                                };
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
                                                    theme::status_pill(ui, t(L, "in_use"), true);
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
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "net_devices")));
                    ui.add_space(10.0);
                    let devices: Vec<_> = st
                        .devices
                        .iter()
                        .filter(|d| is_product_network_device(d))
                        .collect();
                    if devices.is_empty() {
                        ui.label(theme::muted(if L == UiLang::En {
                            "No network devices"
                        } else {
                            "无网络设备"
                        }));
                    }
                    for d in devices {
                        let shown_raw = device_display_state(st.wifi_enabled, d);
                        let shown = if L == UiLang::En {
                            match shown_raw.as_str() {
                                "已连接" => t(L, "connected").to_string(),
                                "未连接" => t(L, "disconnected").to_string(),
                                "无线已关闭" => "Wi‑Fi off".into(),
                                "接口未就绪（无法扫描）" => "Not ready (cannot scan)".into(),
                                other => other.to_string(),
                            }
                        } else {
                            shown_raw.clone()
                        };
                        let dtype_label = if d.dtype.eq_ignore_ascii_case("wifi")
                            || d.dtype == "802-11-wireless"
                        {
                            t(L, "wireless")
                        } else if d.dtype.eq_ignore_ascii_case("ethernet") {
                            t(L, "wired")
                        } else if d.dtype.eq_ignore_ascii_case("loopback") {
                            t(L, "loopback")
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
                                        let ok = shown_raw == "已连接";
                                        theme::status_pill(ui, &shown, ok);
                                    },
                                );
                            });
                            if !d.connection.is_empty() && d.connection != "--" {
                                ui.add_space(4.0);
                                let conn_l = if L == UiLang::En { "Link" } else { "连接" };
                                ui.label(theme::muted(format!("{conn_l} · {}", d.connection)));
                            }
                        });
                        ui.add_space(8.0);
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "saved_connections")));
                    ui.add_space(8.0);
                    if st.connections.is_empty() {
                        ui.label(theme::muted(t(L, "no_saved_nets")));
                    } else {
                        for c in st.connections.iter().take(12) {
                            let name = c.name.clone();
                            let active = !c.device.is_empty() && c.device != "--";
                            let kind = if c.ctype.contains("wireless") || c.ctype == "802-11-wireless"
                            {
                                t(L, "wireless")
                            } else if c.ctype.contains("ethernet") {
                                t(L, "wired")
                            } else {
                                c.ctype.as_str()
                            };
                            let inactive = t(L, "inactive");
                            theme::setting_row(
                                ui,
                                &name,
                                &format!(
                                    "{} · {}",
                                    kind,
                                    if active { c.device.as_str() } else { inactive }
                                ),
                                |ui| {
                                    if active {
                                        if theme::secondary_button(ui, t(L, "disconnect")).clicked()
                                        {
                                            self.apply_msg(
                                                connection_down(&name)
                                                    .map(|_| {
                                                        if L == UiLang::En {
                                                            format!("Disconnected {name}")
                                                        } else {
                                                            format!("已断开 {name}")
                                                        }
                                                    })
                                                    .map_err(|e| e.message),
                                            );
                                        }
                                    } else if theme::primary_button(ui, t(L, "connect"), true)
                                        .clicked()
                                    {
                                        self.apply_msg(
                                            connection_up(&name)
                                                .map(|_| {
                                                    if L == UiLang::En {
                                                        format!("Connected {name}")
                                                    } else {
                                                        format!("已连接 {name}")
                                                    }
                                                })
                                                .map_err(|e| e.message),
                                        );
                                    }
                                },
                            );
                            ui.add_space(6.0);
                        }
                    }
                });
            }
        }
    }

    fn ui_bluetooth(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.bluetooth.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title(t(L, "bluetooth_section")));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(ui, &st.summary, st.powered == Some(true));
                        });
                    });
                    ui.add_space(8.0);
                    theme::kv_row(ui, t(L, "backend"), &st.backend);
                    ui.add_space(12.0);
                    match st.powered {
                        Some(p) => {
                            let label = if p { t(L, "close") } else { t(L, "open") };
                            theme::setting_row(ui, t(L, "bt_power"), t(L, "bt_power_hint"), |ui| {
                                if theme::primary_button(ui, label, true).clicked() {
                                    let want = !p;
                                    self.apply_msg(
                                        set_bluetooth_powered(want)
                                            .map(|_| {
                                                if L == UiLang::En {
                                                    format!("Bluetooth power → {want}")
                                                } else {
                                                    format!("蓝牙电源 → {want}")
                                                }
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            });
                        }
                        None => self.show_err(
                            ui,
                            if L == UiLang::En {
                                "Bluetooth power unknown (backend did not return Powered)"
                            } else {
                                "蓝牙电源状态未知，无法提供开关（后端未返回 Powered）"
                            },
                        ),
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "bt_paired")));
                    ui.add_space(10.0);
                    if st.devices.is_empty() {
                        ui.label(theme::muted(t(L, "bt_none")));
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
                                                if d.connected {
                                                    t(L, "connected")
                                                } else {
                                                    t(L, "paired")
                                                },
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
        let L = self.ui_lang;
        match self.panels.display.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "display_section")));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(&st.summary).color(theme::text()).size(14.0));
                    ui.add_space(4.0);
                    theme::kv_row(ui, t(L, "backend"), &st.backend);
                    ui.add_space(12.0);
                    if theme::primary_button(ui, t(L, "next_resolution"), true).clicked() {
                        self.apply_msg(
                            cycle_next_mode(&st).map_err(|e| e.message),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(L, "display_hint")));
                    if let Some(o) = st.outputs.iter().find(|o| o.connected && o.primary).or_else(|| st.outputs.iter().find(|o| o.connected)) {
                        ui.add_space(10.0);
                        let quick = if L == UiLang::En { "Quick pick" } else { "快速选择" };
                        ui.label(theme::muted(format!("{quick} · {}", o.name)));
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
                                theme::status_pill(ui, t(L, "primary_display"), true);
                            }
                            theme::status_pill(
                                ui,
                                if o.connected { t(L, "connected") } else { t(L, "disconnected") },
                                o.connected,
                            );
                        });
                        if !o.current_mode.is_empty() {
                            ui.add_space(8.0);
                            theme::kv_row(ui, t(L, "current_mode"), &o.current_mode);
                        }
                        if !o.modes.is_empty() {
                            ui.add_space(8.0);
                            let avail = if L == UiLang::En { "Available" } else { "可用" };
                            ui.label(theme::muted(format!("{avail} · {}", o.modes.join("  ·  "))));
                        }
                    });
                    ui.add_space(10.0);
                }
            }
        }
    }

    fn ui_sound(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.sound.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title(t(L, "sound_out")));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::status_pill(
                                ui,
                                if st.muted { t(L, "muted") } else { t(L, "playing") },
                                !st.muted,
                            );
                        });
                    });
                    ui.add_space(8.0);
                    theme::kv_row(ui, t(L, "backend"), &st.backend);
                    theme::kv_row(ui, t(L, "output_device"), &st.sink_name);
                    ui.add_space(14.0);
                    ui.label(theme::muted(t(L, "volume")));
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
                                .map(|_| format!("{} → {v}%", t(L, "volume")))
                                .map_err(|e| e.message),
                        );
                    }
                    ui.add_space(12.0);
                    let mute_label = if st.muted { t(L, "unmute") } else { t(L, "muted") };
                    if theme::secondary_button(ui, mute_label).clicked() {
                        let want = !st.muted;
                        self.apply_msg(
                            set_muted(want)
                                .map(|_| format!("{} → {want}", t(L, "muted")))
                                .map_err(|e| e.message),
                        );
                    }
                    ui.add_space(14.0);
                    ui.label(theme::muted(t(L, "quick_volume")));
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
        let L = self.ui_lang;
        match self.panels.power.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "power_section")));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(&st.summary).color(theme::text()).size(15.0).strong());
                    ui.add_space(6.0);
                    theme::kv_row(ui, t(L, "backend"), &st.backend);
                    if !st.state.is_empty() {
                        theme::kv_row(ui, t(L, "status"), &st.state);
                    }
                    if let Some(p) = st.percentage {
                        ui.add_space(12.0);
                        theme::accent_progress(ui, (p as f32 / 100.0).clamp(0.0, 1.0));
                        let batt = if L == UiLang::En {
                            format!("Charge {p}%")
                        } else {
                            format!("电量 {p}%")
                        };
                        ui.label(theme::dim(batt));
                    }
                    if let Some(sec) = st.time_to_empty_sec {
                        let mins = sec / 60;
                        let eta = if L == UiLang::En {
                            if mins >= 60 {
                                format!("{} h {} min", mins / 60, mins % 60)
                            } else {
                                format!("{mins} min")
                            }
                        } else if mins >= 60 {
                            format!("{} 小时 {} 分", mins / 60, mins % 60)
                        } else {
                            format!("{mins} 分钟")
                        };
                        theme::kv_row(
                            ui,
                            if L == UiLang::En { "Time remaining" } else { "预计可用" },
                            eta,
                        );
                    }
                    if let Some(ob) = st.on_battery {
                        theme::kv_row(
                            ui,
                            if L == UiLang::En { "Power source" } else { "供电" },
                            if ob { t(L, "battery") } else { t(L, "ac_power") },
                        );
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "power_actions")));
                    ui.add_space(6.0);
                    ui.label(theme::muted(if L == UiLang::En {
                        "Suspend puts the system to sleep (may require auth)"
                    } else {
                        "休眠将使系统进入 suspend（可能需要授权）"
                    }));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if theme::secondary_button(ui, t(L, "refresh_battery")).clicked() {
                            self.panels.action_msg.clear();
                            self.refresh_page();
                        }
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, t(L, "suspend_now")).clicked() {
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
        let L = self.ui_lang;
        match self.panels.appearance.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "appearance_section")));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(&st.summary).color(theme::text()).size(14.0));
                    ui.add_space(14.0);
                    ui.label(theme::muted(t(L, "appearance_mode")));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        for scheme in [
                            ColorScheme::PreferLight,
                            ColorScheme::Default,
                            ColorScheme::PreferDark,
                        ] {
                            let selected = st.color_scheme == Some(scheme);
                            let label = match scheme {
                                ColorScheme::PreferLight => t(L, "light"),
                                ColorScheme::PreferDark => t(L, "dark"),
                                ColorScheme::Default => t(L, "default"),
                            };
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
                                            "{}{}",
                                            t(L, "appearance_switched"),
                                            label
                                        )));
                                    }
                                    Err(e) => self.apply_msg(Err(e.message)),
                                }
                            }
                            ui.add_space(6.0);
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(theme::dim(t(L, "appearance_hint")));
                });
            }
        }
    }

    fn ui_datetime(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.datetime.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "datetime_section")));
                    ui.add_space(8.0);
                    if !st.local_time.is_empty() {
                        theme::kv_row(ui, t(L, "local_time"), &st.local_time);
                    }
                    if !st.universal_time.is_empty() {
                        theme::kv_row(ui, t(L, "utc_time"), &st.universal_time);
                    }
                    let tz_show = if st.time_zone.is_empty() {
                        t(L, "unset").to_string()
                    } else {
                        format!(
                            "{}  ·  {}",
                            timezone_display_name(&st.time_zone),
                            st.time_zone
                        )
                    };
                    theme::kv_row(ui, t(L, "timezone"), tz_show);
                    ui.add_space(12.0);
                    if let Some(n) = st.ntp {
                        theme::setting_row(
                            ui,
                            t(L, "auto_time"),
                            t(L, "auto_time_hint"),
                            |ui| {
                                if n {
                                    theme::status_pill(ui, t(L, "on"), true);
                                    ui.add_space(6.0);
                                    if theme::secondary_button(ui, t(L, "close")).clicked() {
                                        self.apply_msg(
                                            set_ntp(false)
                                                .map(|_| t(L, "ntp_off_ok").to_string())
                                                .map_err(|e| e.message),
                                        );
                                    }
                                } else {
                                    theme::status_pill(ui, t(L, "off"), false);
                                    ui.add_space(6.0);
                                    if theme::primary_button(ui, t(L, "open"), true).clicked() {
                                        self.apply_msg(
                                            set_ntp(true)
                                                .map(|_| t(L, "ntp_on_ok").to_string())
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
                    ui.label(theme::section_title(t(L, "common_tz")));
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
                                            format!(
                                                "{}{}",
                                                t(L, "tz_set_ok"),
                                                timezone_display_name(tz)
                                            )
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
                    ui.label(theme::section_title(t(L, "custom_tz")));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.panels.timezone_input)
                                .desired_width(280.0)
                                .hint_text("Asia/Shanghai"),
                        );
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, t(L, "apply")).clicked() {
                            let tz = self.panels.timezone_input.trim().to_string();
                            self.apply_msg(
                                set_timezone(&tz)
                                    .map(|_| {
                                        format!(
                                            "{}{}",
                                            t(L, "tz_set_ok"),
                                            timezone_display_name(&tz)
                                        )
                                    })
                                    .map_err(|e| e.message),
                            );
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(L, "tz_hint")));
                });
            }
        }
    }

    fn ui_region(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.locale.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "region_section")));
                    ui.add_space(8.0);
                    if !st.system_locale.is_empty() {
                        theme::kv_row(
                            ui,
                            t(L, "system_language"),
                            format!(
                                "{}  ·  {}",
                                t_locale_name(L, &st.system_locale),
                                st.system_locale
                            ),
                        );
                    }
                    if !st.lang_env.is_empty() && st.lang_env != st.system_locale {
                        theme::kv_row(
                            ui,
                            t(L, "current_session"),
                            format!(
                                "{}  ·  {}",
                                t_locale_name(L, &st.lang_env),
                                st.lang_env
                            ),
                        );
                    }
                    if !st.x11_layout.is_empty() {
                        theme::kv_row(
                            ui,
                            t(L, "keyboard_layout"),
                            format!(
                                "{}  ·  {}",
                                t_layout_name(L, &st.x11_layout),
                                if st.x11_layout == "(unset)" {
                                    t(L, "unset").to_string()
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
                    ui.label(theme::section_title(t(L, "system_language")));
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(L, "need_relogin")));
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        let choices: Vec<String> = if self.panels.locale_choices.is_empty() {
                            curated_locales().iter().map(|s| (*s).to_string()).collect()
                        } else {
                            self.panels.locale_choices.iter().take(12).cloned().collect()
                        };
                        for loc in choices {
                            let selected = st.system_locale == loc;
                            let label = t_locale_name(L, &loc);
                            let resp = if selected {
                                theme::primary_button(ui, &label, true)
                            } else {
                                theme::secondary_button(ui, &label)
                            };
                            if resp.clicked() && !selected {
                                self.panels.locale_input = loc.clone();
                                match set_system_locale(&loc) {
                                    Ok(()) => {
                                        // Settings chrome follows immediately; top bar needs new session.
                                        let lang_chain =
                                            host::language_env_for_locale(&loc);
                                        self.ui_lang =
                                            ui_lang_from_session(&loc, &loc, &lang_chain);
                                        self.apply_msg(Ok(t(
                                            self.ui_lang,
                                            "lang_applied_reopen",
                                        )
                                        .to_string()));
                                        // Soft logout so top-right clock/menus follow (autologin returns).
                                        request_session_relogin_for_locale();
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
                    ui.label(theme::section_title(t(L, "keyboard_layout")));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for layout in ["cn", "us", "jp", "kr", "gb"] {
                            let selected = st.x11_layout == layout
                                || st.x11_layout.starts_with(&format!("{layout},"));
                            let label = t_layout_name(L, layout);
                            let resp = if selected {
                                theme::primary_button(ui, &label, true)
                            } else {
                                theme::secondary_button(ui, &label)
                            };
                            if resp.clicked() && !selected {
                                let msg_label = t_layout_name(L, layout);
                                self.apply_msg(
                                    set_x11_layout(layout)
                                        .map(|_| {
                                            if L == UiLang::En {
                                                format!("Keyboard layout set to {msg_label}")
                                            } else {
                                                format!("键盘布局已设为{msg_label}")
                                            }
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
                    ui.label(theme::section_title(t(L, "other_locale_code")));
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
                                    let lang_chain = host::language_env_for_locale(&loc);
                                    self.ui_lang =
                                        ui_lang_from_session(&loc, &loc, &lang_chain);
                                    self.apply_msg(Ok(t(self.ui_lang, "lang_applied_reopen")
                                        .to_string()));
                                    request_session_relogin_for_locale();
                                }
                                Err(e) => self.apply_msg(Err(e.message)),
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(L, "locale_advanced_hint")));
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
                    ui.label(theme::dim(
                        "中英：Super+Space / Ctrl+Space（系统 gsd→agentos-ime-toggle）。面板「切换」→ agentos-ime-set。仅 us↔拼音。失败见下方红字。",
                    ));
                    ui.label(theme::muted(format!("后端 {}", st.backend)));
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
                                    // apply_msg refreshes panel; fail-closed on error
                                    self.apply_msg(
                                        set_current_input_source(idx)
                                            .map(|_| format!("已切换到{title}"))
                                            .map_err(|e| e.message),
                                    );
                                    // force re-probe after switch
                                    self.panels.input_method = None;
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

    /// 系统总览（IA 2.0 门面页）：设备 glyph + 名称 + 28px 版本大数 + 硬件表 + 更新入口卡。
    fn ui_overview(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        let unknown = t(L, "ov_unknown");
        let (cpu, cores, mem, disk, gpu) = match &self.panels.sysinfo {
            Some(Ok(s)) => (
                if s.cpu_model.is_empty() { unknown.to_string() } else { s.cpu_model.clone() },
                s.cpu_cores.clone(),
                if s.mem_total.is_empty() { unknown.to_string() } else { s.mem_total.clone() },
                if s.disk_total.is_empty() { unknown.to_string() } else { s.disk_total.clone() },
                if s.gpu_model.is_empty() { unknown.to_string() } else { s.gpu_model.clone() },
            ),
            Some(Err(_)) | None => (
                unknown.to_string(),
                String::new(),
                unknown.to_string(),
                unknown.to_string(),
                unknown.to_string(),
            ),
        };
        let cpu_display = if cores.is_empty() {
            cpu
        } else {
            format!("{cpu} · {cores}{}", t(L, "ov_cores_suffix"))
        };
        let hostname = self.hostname.clone();
        let version = self.host_version.clone();
        let kernel = self.kernel.clone();

        // Hero：设备 glyph + 设备名 + 品牌 + 28px 版本大数
        ui_kit::section_card(ui, None, |ui| {
            ui.horizontal(|ui| {
                ui_kit::device_glyph(ui, 96.0);
                ui.add_space(18.0);
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(&hostname)
                            .color(theme::text())
                            .size(20.0)
                            .strong(),
                    );
                    ui.add_space(2.0);
                    ui.label(theme::muted("AgentOS X"));
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(&version)
                            .color(ACCENT)
                            .size(28.0)
                            .strong(),
                    );
                });
            });
        });
        ui.add_space(16.0);

        // 硬件表（list_row + 发丝分隔）
        ui_kit::section_card(ui, Some(t(L, "ov_hw_section")), |ui| {
            let rows: [(ui_icons::Icon, &str, String); 5] = [
                (ui_icons::Icon::Chip, t(L, "ov_processor"), cpu_display),
                (ui_icons::Icon::Memory, t(L, "ov_memory"), mem),
                (ui_icons::Icon::Disk, t(L, "ov_disk"), disk),
                (ui_icons::Icon::Display, t(L, "ov_graphics"), gpu),
                (ui_icons::Icon::Info, t(L, "kernel"), kernel),
            ];
            let last = rows.len() - 1;
            for (i, (icon, label, value)) in rows.into_iter().enumerate() {
                ui_kit::list_row(ui, Some(icon), label, None, |ui| {
                    ui.label(egui::RichText::new(value).color(theme::text()).size(13.0));
                });
                if i != last {
                    ui_kit::hairline(ui);
                }
            }
        });
        ui.add_space(16.0);

        // 软件更新入口卡（整行可点 → 跳系统更新页）
        ui_kit::section_card(ui, None, |ui| {
            let row = ui_kit::list_row(
                ui,
                Some(ui_icons::Icon::SystemUpdate),
                t(L, "ov_update_entry"),
                Some(t(L, "ov_update_hint")),
                |ui| {
                    ui_icons::paint(ui, ui_icons::Icon::ChevronRight, 16.0, theme::text_muted());
                },
            );
            let click = ui.interact(
                row.rect,
                ui.id().with("ov_update_entry"),
                egui::Sense::click(),
            );
            if click.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if click.clicked() {
                self.jump_to(SettingsPageId::SystemUpdate);
            }
        });
        ui.add_space(10.0);
        ui.label(theme::dim(t(L, "about_settings_note")));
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
    // E-20260802: agentos-updated crash-loop (226/NAMESPACE) makes bare gdbus block the
    // UI thread on SystemUpdate page (poll every 2s) → panel freezes. Cap wait at 3s.
    let use_timeout = host::which("timeout").is_some();
    let map_fail = |status: std::process::ExitStatus, stderr: &[u8], stdout: &[u8]| -> String {
        let code = status.code().unwrap_or(-1);
        if code == 124 {
            return "系统更新服务无响应（超时）。请检查 agentos-updated 是否运行。".into();
        }
        let err = String::from_utf8_lossy(stderr);
        let out = String::from_utf8_lossy(stdout);
        if !err.trim().is_empty() {
            err.trim().to_string()
        } else if !out.trim().is_empty() {
            out.trim().to_string()
        } else {
            "系统更新服务不可用（agentos-updated 未就绪）".into()
        }
    };

    if host::which("gdbus").is_some() {
        let mut cmd = if use_timeout {
            let mut c = Command::new("timeout");
            c.args(["3", "gdbus"]);
            c
        } else {
            Command::new("gdbus")
        };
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
            return Err(map_fail(output.status, &output.stderr, &output.stdout));
        }
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }

    let mut cmd = if use_timeout {
        let mut c = Command::new("timeout");
        c.args(["3", "busctl"]);
        c
    } else {
        Command::new("busctl")
    };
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
        return Err(map_fail(output.status, &output.stderr, &output.stdout));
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
        // IA 2.0（M1）：总览门面页居首，分组 系统/网络与连接/设备/个人/语言与时间/账户与安全
        let ids: Vec<&str> = Page::all().iter().map(|p| p.id()).collect();
        assert_eq!(
            ids,
            vec![
                "overview",
                "system_update",
                "network",
                "bluetooth",
                "display",
                "sound",
                "power",
                "keyboard_mouse",
                "appearance",
                "region",
                "input_method",
                "datetime",
                "users",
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
        assert_eq!(Page::Overview.title(UiLang::Zh), "系统总览");
        assert_eq!(Page::Overview.title(UiLang::En), "Overview");
        assert_eq!(Page::InputMethod.nav_group(UiLang::Zh), "语言与时间");
        assert_eq!(Page::InputMethod.nav_group(UiLang::En), "Language & time");
        assert_eq!(Page::Network.nav_group(UiLang::Zh), "网络与连接");
        assert_eq!(Page::Users.nav_group(UiLang::Zh), "账户与安全");
        assert_eq!(Page::KeyboardMouse.nav_group(UiLang::En), "Devices");
    }
}
