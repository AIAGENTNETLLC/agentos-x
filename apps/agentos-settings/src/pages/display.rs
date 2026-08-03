//! 显示（M2 自 main.rs 迁入 + P3/P5 修复）：
//! - P3-c：卡标题用人性化名（内置/外接显示器），eDP-1/HDMI-1 裸接口名降为副题灰字。
//! - P5：分辨率 ComboRow 取代「切换下一个」循环盲按与 chip 平铺；当前刷新率成行显示。
//! - 缩放 Segmented 暂缓：无诚实后端（xrandr --scale 为模糊缩放，不做假开关）→ M3 定案。

use eframe::egui;

use crate::host::{fmt_rate_hz, output_name_key, set_display_mode};
use crate::i18n::{t, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_display(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.display.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                for o in &st.outputs {
                    if !o.connected {
                        continue;
                    }
                    let human = t(L, output_name_key(&o.name));
                    let raw_name = o.name.clone();
                    ui_kit::section_card(ui, None, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(human)
                                    .color(theme::text())
                                    .size(15.0)
                                    .strong(),
                            );
                            ui.add_space(6.0);
                            ui.label(theme::dim(&raw_name));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if o.primary {
                                        theme::status_pill(ui, t(L, "primary_display"), true);
                                    }
                                },
                            );
                        });
                        ui.add_space(10.0);
                        // 分辨率 ComboRow（host 真值驱动：选中档即写 xrandr，读回验证后才上桌）
                        if !o.modes.is_empty() {
                            let items: Vec<String> =
                                o.modes.iter().map(|m| m.replace('x', "×")).collect();
                            let mut sel = o
                                .modes
                                .iter()
                                .position(|m| m == &o.current_mode)
                                .unwrap_or(0);
                            if ui_kit::combo_row(
                                ui,
                                Some(ui_icons::Icon::Display),
                                t(L, "resolution"),
                                None,
                                &items,
                                &mut sel,
                            ) {
                                let out_name = o.name.clone();
                                let mode = o.modes[sel].clone();
                                self.apply_msg(
                                    set_display_mode(&out_name, &mode)
                                        .map(|_| format!("{out_name} → {mode}"))
                                        .map_err(|e| e.message),
                                );
                            }
                            ui_kit::hairline(ui);
                        }
                        // 刷新率行（无速率信息则隐藏，不造空行）
                        let rate = fmt_rate_hz(&o.rate);
                        if !rate.is_empty() {
                            ui_kit::list_row(
                                ui,
                                Some(ui_icons::Icon::Info),
                                t(L, "refresh_rate"),
                                None,
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(format!("{rate} Hz"))
                                            .color(theme::text())
                                            .size(13.0),
                                    );
                                },
                            );
                        }
                    });
                    ui.add_space(12.0);
                }
                if !st.outputs.iter().any(|o| o.connected) {
                    ui_kit::empty_state(
                        ui,
                        ui_icons::Icon::Display,
                        t(L, "display_section"),
                        if L == UiLang::En {
                            "No connected display"
                        } else {
                            "无已连接显示器"
                        },
                        None,
                    );
                }
            }
        }
    }
}
