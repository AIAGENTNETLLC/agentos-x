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
    curated_locales, probe_appearance, probe_locale, scheme_to_chrome_mode, AppearanceState,
    BluetoothState, ChromeMode as HostChromeMode, DateTimeState, DisplayState, InputMethodState,
    KeyboardState, LocaleState, NetworkState, PointerState, PowerState, SoundState, UsersState,
    WifiAccessPoint,
};
use ota_logic::{interpret_check_json_lang, interpret_status_json_lang, pick_version_from_stamps};
use i18n::{
    t, t_nav_group, t_page_subtitle, t_page_title, ui_lang_from_session, UiLang,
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
use std::time::Instant;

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
    let lang = detect_ui_lang_inner();
    crate::i18n::set_ui_lang(lang);
    lang
}

fn detect_ui_lang_inner() -> UiLang {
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
    /// M3 拖动守卫：指针速度拖动中，轮询回包不回写速度槽（同音量纪律）。
    pointer_dragging: bool,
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
            pointer_dragging: false,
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
    /// M3：页切换动效锚点（切页瞬间记录，内容区 160ms 淡入 + 微移）。
    page_anim_start: Option<Instant>,
    /// F3：壁纸纹理缓存（原路径 → GPU 纹理；worker 解码，此处只上传一次复用）。
    wp_tex: std::collections::HashMap<String, egui::TextureHandle>,
}

/// 全部 13 页由 Poller 供数（M2 六页 + M3 七页），UI 线程零探测（E-9）。
fn poll_targets(page: Page) -> &'static [PollTarget] {
    match page {
        Page::Overview => &[PollTarget::SysInfo],
        Page::SystemUpdate => &[PollTarget::Ota],
        Page::Network => &[PollTarget::Network, PollTarget::WifiList],
        Page::Bluetooth => &[PollTarget::Bluetooth],
        Page::Display => &[PollTarget::Display],
        Page::Sound => &[PollTarget::Sound],
        Page::Power => &[PollTarget::Power],
        Page::Appearance => &[PollTarget::Appearance],
        Page::DateTime => &[PollTarget::DateTime],
        Page::Region => &[PollTarget::Region],
        Page::InputMethod => &[PollTarget::InputMethod],
        Page::KeyboardMouse => &[PollTarget::Keyboard, PollTarget::Pointer],
        Page::Users => &[PollTarget::Users],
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
            page_anim_start: None,
            wp_tex: std::collections::HashMap::new(),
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

    /// 轮询回包差分落槽（15 目标全量）——内容相同零写入（画面零变化）；守卫拖动中的滑块槽。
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
            PollPayload::Power(res) => {
                if self.panels.power.as_ref() != Some(&res) {
                    self.panels.power = Some(res);
                }
            }
            PollPayload::Appearance(res) => {
                if self.panels.appearance.as_ref() != Some(&res) {
                    self.panels.appearance = Some(res);
                }
            }
            PollPayload::DateTime(res) => {
                // 时区输入框仅首采灌入：用户编辑中不被轮询回写（防打字被抢）
                if let Ok(ref d) = res {
                    if self.panels.timezone_input.is_empty() {
                        self.panels.timezone_input = d.time_zone.clone();
                    }
                }
                if self.panels.datetime.as_ref() != Some(&res) {
                    self.panels.datetime = Some(res);
                }
            }
            PollPayload::Region(res, choices) => {
                if !choices.is_empty() && choices != self.panels.locale_choices {
                    self.panels.locale_choices = choices;
                }
                // locale 输入框同纪律：仅空槽灌入，编辑中不回写
                if let Ok(ref l) = res {
                    if self.panels.locale_input.is_empty() {
                        self.panels.locale_input = if l.system_locale.is_empty() {
                            l.lang_env.clone()
                        } else {
                            l.system_locale.clone()
                        };
                    }
                }
                if self.panels.locale.as_ref() != Some(&res) {
                    self.panels.locale = Some(res);
                }
            }
            PollPayload::InputMethod(res) => {
                if self.panels.input_method.as_ref() != Some(&res) {
                    self.panels.input_method = Some(res);
                }
            }
            PollPayload::Keyboard(res) => {
                if self.panels.keyboard.as_ref() != Some(&res) {
                    self.panels.keyboard = Some(res);
                }
            }
            PollPayload::Pointer(res) => {
                // 拖动守卫：拖滑块期间整槽不回写（同音量纪律）
                if self.panels.pointer_dragging {
                    return;
                }
                if self.panels.pointer.as_ref() != Some(&res) {
                    // 首采/系统侧改速度 → 滑块跟手（用户未在拖）
                    if let Ok(ref p) = res {
                        if let Some(s) = p.speed {
                            self.panels.pointer_speed_slider = s;
                        }
                    }
                    self.panels.pointer = Some(res);
                }
            }
            PollPayload::Users(res) => {
                if self.panels.users.as_ref() != Some(&res) {
                    self.panels.users = Some(res);
                }
            }
        }
    }

    /// Host control → typed outcome → 即刻重采（13 页全量 kick worker，UI 线程零同步探测）。
    fn apply_outcome(&mut self, outcome: ApplyOutcome) {
        self.panels.action_ok = outcome.is_success();
        // Success: no banner (state is the proof). Failure: show honest error only.
        if outcome.is_success() {
            self.panels.action_msg.clear();
        } else {
            self.panels.action_msg = linkage_status_line(&outcome, None);
        }
        for &t in poll_targets(self.page) {
            self.poller.kick(t);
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
        // M3：页切换动效锚点（内容区 160ms 淡入 + 微移，update() 消费）
        self.page_anim_start = Some(Instant::now());
    }

    /// Clear cached probes so the new page's Poller 首采前不闪旧页缓存。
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
                                    let control = if lang == UiLang::En {
                                        h.title_en.as_str()
                                    } else {
                                        h.title_zh.as_str()
                                    };
                                    let label = if h.control_id.is_empty() {
                                        page_title.to_string()
                                    } else {
                                        format!("{} · {}", page_title, control)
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

                // G3 修复：导航列表包 ScrollArea——小窗下靠后的页（外观/用户…）
                // 不可见、无滚动条，只能拉大窗口。footer 预留固定高度跟在下方
                //（不用 bottom_up 叠布局：实测吞掉剩余高度致导航灭失，回归实证）。
                let footer_h = 44.0;
                let nav_h = (ui.available_height() - footer_h).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(nav_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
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
                    });

                ui.add_space(6.0);
                ui.label(theme::dim(t(lang, "footer")));
                ui.label(theme::muted("AgentNet"));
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

                // M3：页切换动效——内容区 160ms 淡入 + 8px 微移（ease-out；页头稳定不动）。
                // 动画进行时每帧请求重绘；结束即清锚点，静态页零重绘开销。
                let mut anim_opacity = 1.0_f32;
                let mut anim_lift = 0.0_f32;
                if let Some(t0) = self.page_anim_start {
                    let t = (t0.elapsed().as_secs_f32() / 0.16).min(1.0);
                    if t >= 1.0 {
                        self.page_anim_start = None;
                    } else {
                        let e = 1.0 - (1.0 - t) * (1.0 - t);
                        anim_opacity = e;
                        anim_lift = (1.0 - e) * 8.0;
                        ui.ctx().request_repaint();
                    }
                }

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if anim_opacity < 1.0 {
                            ui.set_opacity(anim_opacity);
                            ui.add_space(anim_lift);
                        }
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
