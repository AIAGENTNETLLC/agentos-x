//! 系统更新（M2 自 main.rs 迁入）— 签名 OTA；状态由后台 Poller::Ota 供给（2s/失败 8s 退避，E-9）。

use eframe::egui;

use crate::i18n::{t, UiLang};
use crate::theme;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_system_update(&mut self, ui: &mut egui::Ui) {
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
}
