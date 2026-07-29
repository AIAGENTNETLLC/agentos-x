//! AgentOS Settings — native system settings UI (product path).
//!
//! **Not** gnome-control-center / agentos-control-center fork.
//! System Update talks to `cloud.aiagentnet.UpdateManager` via gdbus/python.
//! Decision: delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ota_logic;

use eframe::egui;
use ota_logic::{
    extract_gdbus_string, interpret_check_json, interpret_status_json, pick_version_from_stamps,
};
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([720.0, 480.0])
            .with_title("AgentOS 设置"),
        ..Default::default()
    };
    eframe::run_native(
        "AgentOS 设置",
        options,
        Box::new(|cc| {
            // Prefer CJK-capable fonts if system has them
            let mut fonts = egui::FontDefinitions::default();
            for candidate in [
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                "/System/Library/Fonts/PingFang.ttc",
            ] {
                if let Ok(data) = std::fs::read(candidate) {
                    fonts.font_data.insert(
                        "cjk".to_owned(),
                        egui::FontData::from_owned(data),
                    );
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    SystemUpdate,
    Network,
    Display,
    Sound,
    Power,
    About,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::SystemUpdate => "系统更新",
            Page::Network => "网络",
            Page::Display => "显示",
            Page::Sound => "声音",
            Page::Power => "电源",
            Page::About => "关于",
        }
    }

    fn all() -> &'static [Page] {
        &[
            Page::SystemUpdate,
            Page::Network,
            Page::Display,
            Page::Sound,
            Page::Power,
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

struct SettingsApp {
    page: Page,
    ota: OtaUi,
    host_version: String,
    hostname: String,
}

impl SettingsApp {
    fn new() -> Self {
        Self {
            page: Page::SystemUpdate,
            ota: OtaUi::default(),
            host_version: read_host_version(),
            hostname: read_hostname(),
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
                // refresh current from status if possible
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
                // Keep prior human line on idle without error if we already have one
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
        // light poll while on update page
        if self.page == Page::SystemUpdate && self.ota.last_poll.elapsed() > Duration::from_secs(2)
        {
            self.poll_ota_status();
        }

        egui::SidePanel::left("nav")
            .exact_width(200.0)
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.heading("设置");
                ui.label(egui::RichText::new("AgentOS X").weak().small());
                ui.add_space(8.0);
                ui.separator();
                for p in Page::all() {
                    let selected = self.page == *p;
                    if ui
                        .selectable_label(selected, p.title())
                        .clicked()
                    {
                        self.page = *p;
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
            ui.heading(self.page.title());
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(12.0);
            match self.page {
                Page::SystemUpdate => self.ui_system_update(ui),
                Page::About => self.ui_about(ui),
                Page::Network | Page::Display | Page::Sound | Page::Power => {
                    self.ui_placeholder(ui)
                }
            }
        });
    }
}

impl SettingsApp {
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
            let check = ui.add_enabled(!self.ota.busy, egui::Button::new("检查更新"));
            if check.clicked() {
                self.ota_check();
            }
            let apply = ui.add_enabled(
                !self.ota.busy && self.ota.update_available,
                egui::Button::new("立即更新"),
            );
            if apply.clicked() {
                self.ota_apply();
            }
        });

        ui.add_space(8.0);
        ui.label(&self.ota.status_line);
        if self.ota.progress > 0.0 && self.ota.progress < 1.0 {
            ui.add(egui::ProgressBar::new(self.ota.progress).show_percentage());
        }
        if !self.ota.last_error.is_empty() {
            ui.colored_label(egui::Color32::from_rgb(0xC0, 0x40, 0x40), &self.ota.last_error);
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
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "产品设置入口为自研 AgentOS Settings，不再改造 GNOME/Ubuntu 控制中心。",
            )
            .small()
            .weak(),
        );
    }

    fn ui_placeholder(&mut self, ui: &mut egui::Ui) {
        ui.label(format!("「{}」正在接入系统服务。", self.page.title()));
        ui.label(
            egui::RichText::new("本页不会打开 Ubuntu 设置。能力将通过本机服务（D-Bus）提供。")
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
        .unwrap_or_else(|| "localhost".into())
}

/// Call UpdateManager.Check via gdbus (no extra Rust dbus dep in M1).
fn dbus_check() -> Result<Value, String> {
    dbus_call_string("Check", &["s", ""])
}

fn dbus_download() -> Result<(), String> {
    let _ = dbus_call_raw("Download", &["s", ""])?;
    Ok(())
}

fn dbus_get_status() -> Result<Value, String> {
    dbus_call_string("GetStatus", &[])
}

fn dbus_call_string(method: &str, args: &[&str]) -> Result<Value, String> {
    let out = dbus_call_raw(method, args)?;
    // gdbus prints: ('{json}',)
    let json_str = extract_gdbus_string(&out).ok_or_else(|| {
        format!("无法解析 D-Bus 响应（agentos-updated 是否在运行？）: {}", truncate(&out, 160))
    })?;
    serde_json::from_str(&json_str).map_err(|e| format!("JSON 解析失败: {e}"))
}

fn dbus_call_raw(method: &str, type_and_args: &[&str]) -> Result<String, String> {
    if which("gdbus").is_none() && which("busctl").is_none() {
        return Err("系统缺少 gdbus/busctl".into());
    }
    // Prefer gdbus
    if which("gdbus").is_some() {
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
        // gdbus wants signature then values separately for Check s ''
        if method == "Check" || method == "Download" || method == "Install" {
            cmd.arg(""); // empty string channel/version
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
    // busctl fallback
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
    let _ = type_and_args;
    let output = cmd.output().map_err(|e| format!("busctl 执行失败: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn which(bin: &str) -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("PATH") {
        for d in p.split(':') {
            let c = Path::new(d).join(bin);
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}
