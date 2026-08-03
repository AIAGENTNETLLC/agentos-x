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
mod pages;
mod poll;
mod search_index;
mod theme;
mod ui_icons;
mod ui_kit;

use eframe::egui;
use host::{
    curated_locales, curated_timezones,
    list_system_locales,
    locale_session_note, probe_appearance,
    probe_datetime,
    probe_input_method, probe_keyboard, probe_locale, probe_pointer,
    probe_power, probe_users,
    request_password_change,
    scheme_to_chrome_mode, set_color_scheme, set_current_input_source,
    set_keyboard_delay, set_keyboard_repeat_interval, set_natural_scroll,
    request_session_relogin_for_locale, set_ntp, set_pointer_speed,
    set_system_locale,
    set_timezone, set_tap_to_click, set_x11_layout, suspend_system,
    timezone_display_name, AppearanceState, BluetoothState,
    ChromeMode as HostChromeMode, ColorScheme, DateTimeState, DisplayState, InputMethodState,
    KeyboardState, LocaleState, NetworkState, PointerState, PowerState, SoundState, UsersState,
    WifiAccessPoint,
};
use ota_logic::{interpret_check_json_lang, interpret_status_json_lang, pick_version_from_stamps};
use i18n::{
    t, t_layout_name, t_locale_name, t_nav_group, t_page_subtitle, t_page_title,
    ui_lang_from_session, UiLang,
};
use linkage::{
    clear_action_feedback, linkage_status_line, should_show_failure_banner, ApplyOutcome,
};
use poll::{PollPayload, PollTarget, Poller};
use search_index::{related_pages, search_settings, SettingsPageId};
use theme::{ChromeMode, SIDEBAR_W};
use serde_json::Value;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;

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
            let app = SettingsApp::new(cc.egui_ctx.clone());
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
    /// M2 差分渲染：原始 status JSON 串比对，相同则不触任何字段写。
    last_raw: String,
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
            last_raw: String::new(),
        }
    }
}

/// M2：OTA 主动作（检查/下载）在 ad-hoc 线程跑，结果回本通道（E-9：UI 线程零 gdbus）。
enum OtaJob {
    Check(Result<Value, String>),
    Download(Result<(), String>),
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
    /// M2 拖动守卫：音量拖动中，轮询回包不回写音量槽（防拖影/跳变）。
    volume_dragging: bool,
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
            volume_dragging: false,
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
    /// M2：后台轮询调度器（worker 线程探测，UI 线程零阻塞，E-9）。
    poller: Poller,
    /// 唤醒句柄（OTA ad-hoc 线程回包后请求一帧）。
    repaint: egui::Context,
    ota_job_tx: Sender<OtaJob>,
    ota_job_rx: Receiver<OtaJob>,
}

/// M2 页（总览/更新/网络/蓝牙/显示/声音）由 Poller 供数；其余页 M3 前走 ensure_loaded 旧路。
fn poll_targets(page: Page) -> &'static [PollTarget] {
    match page {
        Page::Overview => &[PollTarget::SysInfo],
        Page::SystemUpdate => &[PollTarget::Ota],
        Page::Network => &[PollTarget::Network, PollTarget::WifiList],
        Page::Bluetooth => &[PollTarget::Bluetooth],
        Page::Display => &[PollTarget::Display],
        Page::Sound => &[PollTarget::Sound],
        _ => &[],
    }
}

impl SettingsApp {
    fn new(repaint: egui::Context) -> Self {
        let scheme = probe_appearance().ok().and_then(|a| a.color_scheme);
        let host_mode = scheme_to_chrome_mode(scheme);
        let chrome_mode = match host_mode {
            HostChromeMode::Light => ChromeMode::Light,
            HostChromeMode::Dark => ChromeMode::Dark,
        };
        let (ota_job_tx, ota_job_rx) = channel();
        let mut poller = Poller::new(repaint.clone());
        poller.set_active(poll_targets(Page::Overview));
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
            poller,
            repaint,
            ota_job_tx,
            ota_job_rx,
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


    /// 同步重探——仅供 M3 未迁页使用；M2 页（poll_targets 非空）由 Poller 供数，禁入此路。
    fn refresh_page(&mut self) {
        // keep action_msg for linkage feedback; clear only explicit nav
        match self.page {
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
            // M2 页：后台轮询供数，UI 线程零探测（E-9）
            Page::Overview
            | Page::SystemUpdate
            | Page::Network
            | Page::Bluetooth
            | Page::Display
            | Page::Sound => {}
        }
    }

    fn ensure_loaded(&mut self) {
        // M2 页由 Poller 首采供数（worker spawn 即采），无需同步加载。
        if !poll_targets(self.page).is_empty() {
            return;
        }
        let need = match self.page {
            Page::Power => self.panels.power.is_none(),
            Page::Appearance => self.panels.appearance.is_none(),
            Page::DateTime => self.panels.datetime.is_none(),
            Page::Region => self.panels.locale.is_none(),
            Page::InputMethod => self.panels.input_method.is_none(),
            Page::KeyboardMouse => {
                self.panels.keyboard.is_none() || self.panels.pointer.is_none()
            }
            Page::Users => self.panels.users.is_none(),
            Page::Overview
            | Page::SystemUpdate
            | Page::Network
            | Page::Bluetooth
            | Page::Display
            | Page::Sound => false,
        };
        if need {
            self.refresh_page();
        }
    }

    fn ota_en(&self) -> bool {
        self.ui_lang == UiLang::En
    }

    /// M2：检查更新 → ad-hoc 线程（gdbus 有 3s 超时纪律，但 UI 线程一律不等）。
    fn ota_check(&mut self) {
        if self.ota.busy {
            return;
        }
        let en = self.ota_en();
        self.ota.busy = true;
        self.ota.status_line = if en {
            "Checking for updates…".into()
        } else {
            "正在检查更新…".into()
        };
        self.ota.last_error.clear();
        let tx = self.ota_job_tx.clone();
        let ctx = self.repaint.clone();
        thread::spawn(move || {
            let r = host::dbus_check();
            let _ = tx.send(OtaJob::Check(r));
            ctx.request_repaint();
        });
    }

    fn ota_apply(&mut self) {
        let en = self.ota_en();
        if self.ota.busy {
            return;
        }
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
        let tx = self.ota_job_tx.clone();
        let ctx = self.repaint.clone();
        thread::spawn(move || {
            let r = host::dbus_download();
            let _ = tx.send(OtaJob::Download(r));
            ctx.request_repaint();
        });
    }

    /// OTA 动作回包（update() 开头 drain）。
    fn handle_ota_job(&mut self, job: OtaJob) {
        let en = self.ota_en();
        match job {
            OtaJob::Check(Ok(info)) => {
                let view = interpret_check_json_lang(&info, en);
                self.ota.update_available = view.update_available;
                self.ota.target_version = view.target_version;
                self.ota.size_label = view.size_label;
                self.ota.notes = view.notes;
                self.ota.status_line = view.status_line;
                // 状态即刻对齐（后台 2s 轮询之外的第一时间真值）
                self.poller.kick(PollTarget::Ota);
            }
            OtaJob::Check(Err(e)) => {
                self.ota.update_available = false;
                self.ota.last_error = e.clone();
                self.ota.status_line = if en {
                    format!("Check failed: {e}")
                } else {
                    format!("检查失败：{e}")
                };
            }
            OtaJob::Download(Ok(())) => {
                self.ota.status_line = if en {
                    "Update submitted; refreshing status…".into()
                } else {
                    "更新已提交，正在刷新状态…".into()
                };
                self.poller.kick(PollTarget::Ota);
            }
            OtaJob::Download(Err(e)) => {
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

    /// M2：Poller::Ota 回包 → 已解析 Value（差分比对在 apply_poll 完成）。
    fn apply_ota_status(&mut self, st: &Value) {
        let en = self.ota_en();
        self.ota.last_error.clear();
        let sv = interpret_status_json_lang(st, en);
        if let Some(c) = sv.current_version {
            self.ota.current_version = c.clone();
            self.host_version = c;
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

    /// M2：轮询回包差分落槽——内容相同零写入（画面零变化）；守卫拖动中的音量槽。
    fn apply_poll(&mut self, r: poll::PollResult) {
        match r.payload {
            PollPayload::SysInfo(res) => {
                if self.panels.sysinfo.as_ref() != Some(&res) {
                    self.panels.sysinfo = Some(res);
                }
            }
            PollPayload::Network(res) => {
                if self.panels.network.as_ref() != Some(&res) {
                    self.panels.network = Some(res);
                }
            }
            PollPayload::WifiList(res) => {
                if self.panels.wifi_list.as_ref() != Some(&res) {
                    self.panels.wifi_list = Some(res);
                }
            }
            PollPayload::Bluetooth(res) => {
                if self.panels.bluetooth.as_ref() != Some(&res) {
                    self.panels.bluetooth = Some(res);
                }
            }
            PollPayload::Display(res) => {
                if self.panels.display.as_ref() != Some(&res) {
                    self.panels.display = Some(res);
                }
            }
            PollPayload::Sound(res) => {
                // 拖动守卫：拖滑块期间整槽不回写（松手 apply 后 kick 会立即补真值）
                if self.panels.volume_dragging {
                    return;
                }
                if self.panels.sound.as_ref() != Some(&res) {
                    // 首采/系统侧改音量 → 滑块跟手（用户未在拖）
                    if let Ok(ref s) = res {
                        self.panels.volume_slider = s.volume_pct as f32;
                    }
                    self.panels.sound = Some(res);
                }
            }
            PollPayload::Ota(res) => match res {
                Ok(raw) => {
                    if raw != self.ota.last_raw {
                        self.ota.last_raw = raw;
                        match serde_json::from_str::<Value>(&self.ota.last_raw) {
                            Ok(v) => self.apply_ota_status(&v),
                            Err(e) => self.ota.last_error = format!("JSON 解析失败: {e}"),
                        }
                    }
                }
                Err(e) => self.ota.last_error = e,
            },
            // M3 页目标本批不激活；防御性忽略
            _ => {}
        }
    }

    /// Host control → typed outcome → 即刻重采（M2 页 kick worker；M3 页同步重探）。
    fn apply_outcome(&mut self, outcome: ApplyOutcome) {
        self.panels.action_ok = outcome.is_success();
        // Success: no banner (state is the proof). Failure: show honest error only.
        if outcome.is_success() {
            self.panels.action_msg.clear();
        } else {
            self.panels.action_msg = linkage_status_line(&outcome, None);
        }
        let targets = poll_targets(self.page);
        if targets.is_empty() {
            self.refresh_page();
        } else {
            for &t in targets {
                self.poller.kick(t);
            }
        }
    }

    fn apply_msg(&mut self, r: Result<String, String>) {
        self.apply_outcome(ApplyOutcome::from_result(r));
    }

    fn jump_to(&mut self, id: SettingsPageId) {
        self.page = Page::from_id(id);
        let (msg, ok) = clear_action_feedback();
        self.panels.action_msg = msg;
        self.panels.action_ok = ok;
        // Drop stale probe Err so page switch does not flash previous page errors.
        self.clear_page_probe_slots();
        self.search_query.clear();
        // M2：切页即刻换激活目标集（新页 worker spawn 即首采，旧页 worker 自灭）
        self.poller.set_active(poll_targets(self.page));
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
        // M2：后台轮询回包（worker 已 request_repaint；差分落槽，内容没变则画面零变化）
        let results = self.poller.drain();
        for r in results {
            self.apply_poll(r);
        }
        // M2：OTA 主动作线程回包（E-9：UI 线程从未碰 gdbus）
        while let Ok(job) = self.ota_job_rx.try_recv() {
            self.handle_ota_job(job);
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
                // M2：刷新按钮全灭——数据由后台轮询保持常活，页头不再挂动作
                ui_kit::page_header(ui, page_title, page_subtitle, |_| {});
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
