//! AgentOS Settings — native system settings UI (product path).
//!
//! **Not** gnome-control-center / agentos-control-center fork.
//! Include-now panels use host adapters (NM / BlueZ / xrandr / pactl / UPower / …).
//! Decision: delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md
//! IA: delivery/ANALYSIS_AgentOS_X_设置面板_跨OS信息架构_2026-07-30.md

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
mod ota_logic;

use eframe::egui;
use host::{
    cycle_next_mode, probe_appearance, probe_bluetooth, probe_datetime, probe_display,
    probe_locale, probe_network, probe_power, probe_sound, probe_users, request_password_change,
    set_bluetooth_powered, set_color_scheme, set_muted, set_networking_enabled, set_ntp,
    set_system_locale, set_timezone, set_volume_pct, set_wifi_enabled, suspend_system,
    AppearanceState, BluetoothState, ColorScheme, DateTimeState, DisplayState, LocaleState,
    NetworkState, PowerState, SoundState, UsersState,
};
use ota_logic::{
    extract_gdbus_string, interpret_check_json, interpret_status_json, pick_version_from_stamps,
};
use serde_json::Value;
use std::process::Command;
use std::time::{Duration, Instant};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([780.0, 520.0])
            .with_title("AgentOS 设置"),
        ..Default::default()
    };
    eframe::run_native(
        "AgentOS 设置",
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
            Ok(Box::new(SettingsApp::new()))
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
    Users,
    About,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::SystemUpdate => "系统更新",
            Page::Network => "网络",
            Page::Bluetooth => "蓝牙",
            Page::Display => "显示",
            Page::Sound => "声音",
            Page::Power => "电源",
            Page::Appearance => "外观",
            Page::DateTime => "日期与时间",
            Page::Region => "语言与区域",
            Page::Users => "用户",
            Page::About => "关于",
        }
    }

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
            Page::Users => "users",
            Page::About => "about",
        }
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
            Page::Users,
            Page::About,
        ]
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
            status_line: "就绪".into(),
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
    bluetooth: Option<Result<BluetoothState, String>>,
    display: Option<Result<DisplayState, String>>,
    sound: Option<Result<SoundState, String>>,
    power: Option<Result<PowerState, String>>,
    appearance: Option<Result<AppearanceState, String>>,
    datetime: Option<Result<DateTimeState, String>>,
    locale: Option<Result<LocaleState, String>>,
    users: Option<Result<UsersState, String>>,
    action_msg: String,
    timezone_input: String,
    locale_input: String,
    volume_slider: f32,
}

impl Default for PanelCache {
    fn default() -> Self {
        Self {
            network: None,
            bluetooth: None,
            display: None,
            sound: None,
            power: None,
            appearance: None,
            datetime: None,
            locale: None,
            users: None,
            action_msg: String::new(),
            timezone_input: String::new(),
            locale_input: String::new(),
            volume_slider: 50.0,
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
}

impl SettingsApp {
    fn new() -> Self {
        Self {
            page: Page::SystemUpdate,
            ota: OtaUi::default(),
            host_version: read_host_version(),
            hostname: read_hostname(),
            kernel: read_kernel(),
            panels: PanelCache::default(),
        }
    }

    fn refresh_page(&mut self) {
        self.panels.action_msg.clear();
        match self.page {
            Page::Network => {
                self.panels.network = Some(probe_network().map_err(|e| e.message));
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
            Page::Users => self.panels.users.is_none(),
            Page::About | Page::SystemUpdate => false,
        };
        if need {
            self.refresh_page();
        }
    }

    fn ota_check(&mut self) {
        self.ota.busy = true;
        self.ota.status_line = "正在检查更新…".into();
        self.ota.last_error.clear();
        match dbus_check() {
            Ok(info) => {
                let view = interpret_check_json(&info);
                self.ota.update_available = view.update_available;
                self.ota.target_version = view.target_version;
                self.ota.size_label = view.size_label;
                self.ota.notes = view.notes;
                self.ota.status_line = view.status_line;
                if let Ok(st) = dbus_get_status() {
                    let sv = interpret_status_json(&st);
                    if let Some(c) = sv.current_version {
                        self.ota.current_version = c.clone();
                        self.host_version = c;
                    }
                }
            }
            Err(e) => {
                self.ota.update_available = false;
                self.ota.last_error = e.clone();
                self.ota.status_line = format!("检查失败：{e}");
            }
        }
        self.ota.busy = false;
    }

    fn ota_apply(&mut self) {
        if !self.ota.update_available {
            self.ota.status_line = "没有可安装的更新".into();
            return;
        }
        self.ota.busy = true;
        self.ota.status_line = "正在下载并安装更新…".into();
        self.ota.last_error.clear();
        match dbus_download() {
            Ok(()) => {
                self.ota.status_line = "更新已提交，正在刷新状态…".into();
                self.poll_ota_status();
            }
            Err(e) => {
                self.ota.last_error = e.clone();
                self.ota.status_line = format!("更新失败：{e}");
            }
        }
        self.ota.busy = false;
    }

    fn poll_ota_status(&mut self) {
        match dbus_get_status() {
            Ok(st) => {
                let sv = interpret_status_json(&st);
                if let Some(c) = sv.current_version {
                    self.ota.current_version = c;
                }
                if let Some(t) = sv.target_version {
                    self.ota.target_version = t;
                }
                self.ota.progress = sv.progress;
                if !(sv.status_line == "就绪" && !self.ota.status_line.is_empty()) {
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
}

impl eframe::App for SettingsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.page == Page::SystemUpdate && self.ota.last_poll.elapsed() > Duration::from_secs(2)
        {
            self.poll_ota_status();
        }
        self.ensure_loaded();

        egui::SidePanel::left("nav")
            .exact_width(210.0)
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.heading("设置");
                ui.label(egui::RichText::new("AgentOS X").weak().small());
                ui.add_space(8.0);
                ui.separator();
                for p in Page::all() {
                    let selected = self.page == *p;
                    if ui.selectable_label(selected, p.title()).clicked() {
                        self.page = *p;
                        self.panels.action_msg.clear();
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("原生设置 · 非 Ubuntu 控制中心")
                            .small()
                            .weak(),
                    );
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading(self.page.title());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("刷新").clicked() {
                        self.refresh_page();
                    }
                });
            });
            ui.label(
                egui::RichText::new(format!("id={}", self.page.id()))
                    .small()
                    .weak(),
            );
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(10.0);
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
                Page::Users => self.ui_users(ui),
                Page::About => self.ui_about(ui),
            }
            if !self.panels.action_msg.is_empty() {
                ui.add_space(10.0);
                ui.colored_label(
                    egui::Color32::from_rgb(0x30, 0x90, 0x50),
                    &self.panels.action_msg,
                );
            }
        });
    }
}

impl SettingsApp {
    fn show_err(&self, ui: &mut egui::Ui, e: &str) {
        let _ = self;
        ui.colored_label(egui::Color32::from_rgb(0xC0, 0x40, 0x40), e);
        ui.label(
            egui::RichText::new("这是后端探测结果，不是占位页。可点「刷新」重试。")
                .small()
                .weak(),
        );
    }

    fn ui_system_update(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new("当前系统").strong());
            ui.horizontal(|ui| {
                ui.label("版本");
                ui.monospace(&self.ota.current_version);
            });
            if !self.ota.target_version.is_empty() {
                ui.horizontal(|ui| {
                    ui.label("目标");
                    ui.monospace(&self.ota.target_version);
                    if !self.ota.size_label.is_empty() {
                        ui.label(format!("· {}", self.ota.size_label));
                    }
                });
            }
            if !self.ota.notes.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("说明").strong());
                ui.label(&self.ota.notes);
            }
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.ota.busy, egui::Button::new("检查更新"))
                .clicked()
            {
                self.ota_check();
            }
            if ui
                .add_enabled(
                    !self.ota.busy && self.ota.update_available,
                    egui::Button::new("立即更新"),
                )
                .clicked()
            {
                self.ota_apply();
            }
        });
        ui.add_space(8.0);
        ui.label(&self.ota.status_line);
        if self.ota.progress > 0.0 && self.ota.progress < 1.0 {
            ui.add(egui::ProgressBar::new(self.ota.progress).show_percentage());
        }
        if !self.ota.last_error.is_empty() {
            ui.colored_label(
                egui::Color32::from_rgb(0xC0, 0x40, 0x40),
                &self.ota.last_error,
            );
        }
        ui.add_space(16.0);
        ui.label(
            egui::RichText::new(
                "升级由 agentos-updated 执行（签名 OTA）。本页不调用 apt / Ubuntu 软件更新。",
            )
            .small()
            .weak(),
        );
    }

    fn ui_network(&mut self, ui: &mut egui::Ui) {
        match self.panels.network.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some(w) = st.wifi_enabled {
                        let label = if w { "关闭 Wi‑Fi" } else { "打开 Wi‑Fi" };
                        if ui.button(label).clicked() {
                            match set_wifi_enabled(!w) {
                                Ok(()) => {
                                    self.panels.action_msg = format!("Wi‑Fi → {}", !w);
                                    self.refresh_page();
                                }
                                Err(e) => self.panels.action_msg = e.message,
                            }
                        }
                    }
                    if let Some(n) = st.networking_enabled {
                        let label = if n { "关闭网络" } else { "打开网络" };
                        if ui.button(label).clicked() {
                            match set_networking_enabled(!n) {
                                Ok(()) => {
                                    self.panels.action_msg = format!("networking → {}", !n);
                                    self.refresh_page();
                                }
                                Err(e) => self.panels.action_msg = e.message,
                            }
                        }
                    }
                });
                ui.add_space(8.0);
                ui.label(egui::RichText::new("设备").strong());
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for d in &st.devices {
                        ui.horizontal(|ui| {
                            ui.monospace(&d.name);
                            ui.label(&d.dtype);
                            ui.label(&d.state);
                            if !d.connection.is_empty() && d.connection != "--" {
                                ui.label(&d.connection);
                            }
                        });
                    }
                });
            }
        }
    }

    fn ui_bluetooth(&mut self, ui: &mut egui::Ui) {
        match self.panels.bluetooth.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                ui.add_space(8.0);
                match st.powered {
                    Some(p) => {
                        let label = if p { "关闭蓝牙" } else { "打开蓝牙" };
                        if ui.button(label).clicked() {
                            match set_bluetooth_powered(!p) {
                                Ok(()) => {
                                    self.panels.action_msg = format!("蓝牙电源 → {}", !p);
                                    self.refresh_page();
                                }
                                Err(e) => self.panels.action_msg = e.message,
                            }
                        }
                    }
                    None => {
                        // Should not happen after probe honesty fix; still refuse fake controls
                        self.show_err(
                            ui,
                            "蓝牙电源状态未知，无法提供开关（后端未返回 Powered）",
                        );
                    }
                }
                ui.add_space(8.0);
                ui.label(egui::RichText::new("设备").strong());
                if st.devices.is_empty() {
                    ui.label("暂无已配对设备列表（适配器可能关闭或无配对）。");
                } else {
                    for d in &st.devices {
                        ui.horizontal(|ui| {
                            ui.label(&d.name);
                            ui.monospace(&d.address);
                            if d.connected {
                                ui.label("已连接");
                            }
                        });
                    }
                }
            }
        }
    }

    fn ui_display(&mut self, ui: &mut egui::Ui) {
        match self.panels.display.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                ui.add_space(8.0);
                if ui.button("切换到下一分辨率（主显示器）").clicked() {
                    match cycle_next_mode(&st) {
                        Ok(msg) => {
                            self.panels.action_msg = msg;
                            self.refresh_page();
                        }
                        Err(e) => self.panels.action_msg = e.message,
                    }
                }
                ui.add_space(8.0);
                for o in &st.outputs {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong(&o.name);
                            if o.primary {
                                ui.label("主屏");
                            }
                            ui.label(if o.connected { "已连接" } else { "未连接" });
                            if !o.current_mode.is_empty() {
                                ui.monospace(&o.current_mode);
                            }
                        });
                        if !o.modes.is_empty() {
                            ui.label(format!("可用模式：{}", o.modes.join(", ")));
                        }
                    });
                }
            }
        }
    }

    fn ui_sound(&mut self, ui: &mut egui::Ui) {
        match self.panels.sound.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                ui.label(format!("输出：{}", st.sink_name));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("音量");
                    let resp = ui.add(egui::Slider::new(&mut self.panels.volume_slider, 0.0..=150.0));
                    if resp.drag_stopped() || (resp.changed() && !ui.input(|i| i.pointer.any_down()))
                    {
                        let v = self.panels.volume_slider.round() as u32;
                        match set_volume_pct(v) {
                            Ok(()) => {
                                self.panels.action_msg = format!("音量 → {v}%");
                                self.refresh_page();
                            }
                            Err(e) => self.panels.action_msg = e.message,
                        }
                    }
                });
                let mute_label = if st.muted { "取消静音" } else { "静音" };
                if ui.button(mute_label).clicked() {
                    match set_muted(!st.muted) {
                        Ok(()) => {
                            self.panels.action_msg = format!("静音 → {}", !st.muted);
                            self.refresh_page();
                        }
                        Err(e) => self.panels.action_msg = e.message,
                    }
                }
            }
        }
    }

    fn ui_power(&mut self, ui: &mut egui::Ui) {
        match self.panels.power.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                if let Some(p) = st.percentage {
                    ui.add(egui::ProgressBar::new((p as f32 / 100.0).clamp(0.0, 1.0)).text(format!("{p}%")));
                }
                if !st.state.is_empty() {
                    ui.label(format!("状态：{}", st.state));
                }
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new("休眠将使系统进入 suspend（需 polkit 授权）。")
                        .small()
                        .weak(),
                );
                if ui.button("立即休眠 (suspend)").clicked() {
                    match suspend_system() {
                        Ok(()) => self.panels.action_msg = "已请求 suspend".into(),
                        Err(e) => self.panels.action_msg = e.message,
                    }
                }
            }
        }
    }

    fn ui_appearance(&mut self, ui: &mut egui::Ui) {
        match self.panels.appearance.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                if !st.gtk_theme.is_empty() {
                    ui.label(format!("GTK 主题：{}", st.gtk_theme));
                }
                ui.add_space(8.0);
                ui.label("配色方案");
                ui.horizontal(|ui| {
                    for scheme in [
                        ColorScheme::PreferLight,
                        ColorScheme::Default,
                        ColorScheme::PreferDark,
                    ] {
                        let selected = st.color_scheme == Some(scheme);
                        if ui
                            .selectable_label(selected, scheme.label())
                            .clicked()
                        {
                            match set_color_scheme(scheme) {
                                Ok(()) => {
                                    self.panels.action_msg =
                                        format!("配色 → {}", scheme.as_gsettings());
                                    self.refresh_page();
                                }
                                Err(e) => self.panels.action_msg = e.message,
                            }
                        }
                    }
                });
            }
        }
    }

    fn ui_datetime(&mut self, ui: &mut egui::Ui) {
        match self.panels.datetime.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                if !st.local_time.is_empty() {
                    ui.label(format!("本地时间：{}", st.local_time));
                }
                if !st.universal_time.is_empty() {
                    ui.label(format!("UTC：{}", st.universal_time));
                }
                ui.label(format!("时区：{}", st.time_zone));
                ui.add_space(8.0);
                if let Some(n) = st.ntp {
                    let label = if n { "关闭 NTP" } else { "打开 NTP" };
                    if ui.button(label).clicked() {
                        match set_ntp(!n) {
                            Ok(()) => {
                                self.panels.action_msg = format!("NTP → {}", !n);
                                self.refresh_page();
                            }
                            Err(e) => self.panels.action_msg = e.message,
                        }
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("设置时区");
                    ui.text_edit_singleline(&mut self.panels.timezone_input);
                    if ui.button("应用时区").clicked() {
                        let tz = self.panels.timezone_input.trim().to_string();
                        match set_timezone(&tz) {
                            Ok(()) => {
                                self.panels.action_msg = format!("时区 → {tz}");
                                self.refresh_page();
                            }
                            Err(e) => self.panels.action_msg = e.message,
                        }
                    }
                });
                ui.label(
                    egui::RichText::new("示例：Asia/Shanghai · UTC · America/New_York")
                        .small()
                        .weak(),
                );
            }
        }
    }

    fn ui_region(&mut self, ui: &mut egui::Ui) {
        match self.panels.locale.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                if !st.system_locale.is_empty() {
                    ui.label(format!("系统 locale：{}", st.system_locale));
                }
                if !st.lang_env.is_empty() {
                    ui.label(format!("环境 LANG：{}", st.lang_env));
                }
                if !st.x11_layout.is_empty() {
                    ui.label(format!("X11 布局：{}", st.x11_layout));
                }
                if !st.vc_keymap.is_empty() {
                    ui.label(format!("VC 键位：{}", st.vc_keymap));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("设置 LANG");
                    ui.text_edit_singleline(&mut self.panels.locale_input);
                    if ui.button("应用").clicked() {
                        let loc = self.panels.locale_input.trim().to_string();
                        match set_system_locale(&loc) {
                            Ok(()) => {
                                self.panels.action_msg = format!("locale → {loc}");
                                self.refresh_page();
                            }
                            Err(e) => self.panels.action_msg = e.message,
                        }
                    }
                });
                ui.label(
                    egui::RichText::new("示例：zh_CN.UTF-8 · en_US.UTF-8（通常需管理员权限）")
                        .small()
                        .weak(),
                );
            }
        }
    }

    fn ui_users(&mut self, ui: &mut egui::Ui) {
        match self.panels.users.clone() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui.label(egui::RichText::new(&st.summary).strong());
                ui.label(format!("后端：{}", st.backend));
                ui.label(format!(
                    "当前用户：{} (uid {})",
                    st.current_user, st.current_uid
                ));
                ui.label(format!(
                    "AccountsService：{}",
                    if st.accounts_service {
                        "可用"
                    } else {
                        "未检测到"
                    }
                ));
                ui.add_space(8.0);
                if ui.button("修改当前用户密码 (passwd)").clicked() {
                    match request_password_change() {
                        Ok(m) => self.panels.action_msg = m,
                        Err(e) => self.panels.action_msg = e.message,
                    }
                }
                ui.add_space(8.0);
                ui.label(egui::RichText::new("本机登录用户").strong());
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    for u in &st.human_users {
                        ui.horizontal(|ui| {
                            ui.strong(&u.name);
                            ui.label(format!("uid {}", u.uid));
                            ui.monospace(&u.home);
                            ui.label(&u.shell);
                        });
                    }
                });
            }
        }
    }

    fn ui_about(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("AgentOS X").heading());
        ui.label("自己的系统 · 自己的升级 · 自己的设置");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("主机名");
            ui.monospace(&self.hostname);
        });
        ui.horizontal(|ui| {
            ui.label("系统版本");
            ui.monospace(&self.host_version);
        });
        ui.horizontal(|ui| {
            ui.label("内核");
            ui.monospace(&self.kernel);
        });
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "产品设置入口为自研 AgentOS Settings，不再改造 GNOME/Ubuntu 控制中心。",
            )
            .small()
            .weak(),
        );
        ui.label(
            egui::RichText::new(
                "信息架构对照 Windows 11 / macOS / Ubuntu GNOME，见 delivery/ANALYSIS_…跨OS信息架构。",
            )
            .small()
            .weak(),
        );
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
    use super::Page;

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
                "users",
                "about",
            ]
        );
        assert_eq!(Page::all().len(), 11);
    }

    #[test]
    fn titles_are_chinese_product_labels() {
        assert_eq!(Page::Bluetooth.title(), "蓝牙");
        assert_eq!(Page::Appearance.title(), "外观");
        assert_eq!(Page::DateTime.title(), "日期与时间");
        assert_eq!(Page::Region.title(), "语言与区域");
        assert_eq!(Page::Users.title(), "用户");
    }
}
