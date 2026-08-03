//! 系统总览（M2 自 main.rs 迁入）— 门面页：Hero + 硬件表 + 更新入口卡。

use eframe::egui;

use crate::i18n::t;
use crate::search_index::SettingsPageId;
use crate::theme::{self, ACCENT};
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_overview(&mut self, ui: &mut egui::Ui) {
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
