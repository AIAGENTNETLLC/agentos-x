//! 声音（M2 自 main.rs 迁入 + P3/P5 修复）：
//! - P3-a：输出设备人性化名（`@DEFAULT_AUDIO_SINK@`/alsa/bluez 裸串不再上桌）。
//! - P5：多设备时 ComboRow 真切换默认输出（pactl set-default-sink 读回验证）；
//!   音量快捷 chip 平铺移除（Slider 已直达任意值）；静音换真 Switch；带 dB 读数。
//! - 拖动守卫：滑块拖动中后台轮询不回写音量槽（防拖影），松手应用后即刻 kick 重采。

use eframe::egui;

use crate::host::{set_default_sink, set_muted, set_volume_pct, sink_name_key};
use crate::i18n::t;
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_sound(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.sound.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                // 输出设备卡：多设备 ComboRow / 单设备静态行（皆人性化名）
                ui_kit::section_card(ui, Some(t(L, "sound_out")), |ui| {
                    if st.sinks.len() > 1 {
                        let items: Vec<String> = st
                            .sinks
                            .iter()
                            .map(|s| t(L, sink_name_key(s)).to_string())
                            .collect();
                        let mut sel = st
                            .sinks
                            .iter()
                            .position(|s| s == &st.sink_name)
                            .unwrap_or(0);
                        if ui_kit::combo_row(
                            ui,
                            Some(ui_icons::Icon::Sound),
                            t(L, "output_device"),
                            None,
                            &items,
                            &mut sel,
                        ) {
                            let raw = st.sinks[sel].clone();
                            self.apply_msg(
                                set_default_sink(&raw)
                                    .map(|_| {
                                        format!(
                                            "{} → {}",
                                            t(L, "output_device"),
                                            t(L, sink_name_key(&raw))
                                        )
                                    })
                                    .map_err(|e| e.message),
                            );
                        }
                    } else {
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Sound),
                            t(L, "output_device"),
                            None,
                            |ui| {
                                ui.label(
                                    egui::RichText::new(t(L, sink_name_key(&st.sink_name)))
                                        .color(theme::text())
                                        .size(13.0),
                                );
                            },
                        );
                    }
                });
                ui.add_space(14.0);

                // 音量卡：主滑块（拖动守卫在此）+ dB 读数 + 静音 Switch
                ui_kit::section_card(ui, Some(t(L, "volume")), |ui| {
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::Slider::new(&mut self.panels.volume_slider, 0.0..=150.0)
                                .show_value(true)
                                .suffix("%"),
                        );
                        // 拖动中标记：apply_poll 此时不回写音量槽（差分渲染拖动守卫）
                        self.panels.volume_dragging = resp.dragged();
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
                        if let Some(db) = st.db {
                            ui.label(theme::dim(format!("{db:.1} dB")));
                        }
                    });
                    ui.add_space(10.0);
                    ui_kit::hairline(ui);
                    theme::setting_row(ui, t(L, "muted"), "", |ui| {
                        let mut want = st.muted;
                        if ui_kit::switch(ui, &mut want).changed() && want != st.muted {
                            self.apply_msg(
                                set_muted(want)
                                    .map(|_| format!("{} → {want}", t(L, "muted")))
                                    .map_err(|e| e.message),
                            );
                        }
                    });
                });
            }
        }
    }
}
