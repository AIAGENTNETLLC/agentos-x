//! 蓝牙（M2 自 main.rs 迁入 + P3/P5 修复）：
//! - P3 文案卫生：后端名（BlueZ/bluetoothctl）不再上桌。
//! - P5：电源换真 Switch；空态用 EmptyState（无设备引导文案），不再一行灰字了事。

use eframe::egui;

use crate::host::set_bluetooth_powered;
use crate::i18n::{t, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_bluetooth(&mut self, ui: &mut egui::Ui) {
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
                            theme::status_pill(
                                ui,
                                if st.powered == Some(true) { t(L, "on") } else { t(L, "off") },
                                st.powered == Some(true),
                            );
                        });
                    });
                    ui.add_space(12.0);
                    match st.powered {
                        Some(p) => {
                            theme::setting_row(ui, t(L, "bt_power"), t(L, "bt_power_hint"), |ui| {
                                let mut want = p;
                                if ui_kit::switch(ui, &mut want).changed() && want != p {
                                    self.apply_msg(
                                        set_bluetooth_powered(want)
                                            .map(|_| {
                                                if L == UiLang::En {
                                                    if want {
                                                        "Bluetooth on".to_string()
                                                    } else {
                                                        "Bluetooth off".to_string()
                                                    }
                                                } else if want {
                                                    "已打开蓝牙".to_string()
                                                } else {
                                                    "已关闭蓝牙".to_string()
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
                        if st.powered == Some(true) {
                            ui_kit::empty_state(
                                ui,
                                ui_icons::Icon::Bluetooth,
                                t(L, "bt_empty_title"),
                                t(L, "bt_empty_body"),
                                None,
                            );
                        } else {
                            ui.label(theme::muted(t(L, "bt_off_hint")));
                        }
                    } else {
                        for d in &st.devices {
                            ui_kit::list_row(
                                ui,
                                Some(ui_icons::Icon::Bluetooth),
                                &d.name,
                                Some(&d.address),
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
                            ui_kit::hairline(ui);
                        }
                    }
                });
            }
        }
    }
}
