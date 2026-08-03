//! 键盘与鼠标（M3 自 main.rs 迁入 + i18n 补齐 + P5 组件化）：
//! - 二态（自然滚动/轻触点击）换真 Switch；重复间隔/首次延迟枚举换 ComboRow（当前值不在
//!   预设表时置顶注入，杜绝假选中）。
//! - 指针速度滑块带拖动守卫（panels.pointer_dragging）：拖动中轮询回包不回写速度槽，
//!   松手 apply 后 kick 补真值（同声音页音量纪律）。

use eframe::egui;

use crate::host::{
    set_keyboard_delay, set_keyboard_repeat_interval, set_natural_scroll, set_pointer_speed,
    set_tap_to_click,
};
use crate::i18n::t;
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

const REPEAT_PRESETS: [u32; 5] = [20, 30, 40, 50, 80];
const DELAY_PRESETS: [u32; 5] = [200, 300, 500, 750, 1000];

/// (取值表, 显示项, 当前索引)；当前值不在预设表时置顶注入（杜绝假选中）。
fn ms_combo(cur: u32, presets: &[u32]) -> (Vec<u32>, Vec<String>, usize) {
    let mut vals: Vec<u32> = presets.to_vec();
    if !vals.contains(&cur) {
        vals.insert(0, cur);
    }
    let sel = vals.iter().position(|v| *v == cur).unwrap_or(usize::MAX);
    let items = vals.iter().map(|v| format!("{v} ms")).collect();
    (vals, items, sel)
}

impl SettingsApp {
    pub(crate) fn ui_keyboard_mouse(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        // 键盘卡
        match self.panels.keyboard.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui_kit::section_card(ui, Some(t(L, "kb_section")), |ui| {
                    let mut drew = false;
                    if let Some(cur) = st.repeat_interval_ms {
                        let (vals, items, mut sel) = ms_combo(cur, &REPEAT_PRESETS);
                        if ui_kit::combo_row(
                            ui,
                            Some(ui_icons::Icon::Keyboard),
                            t(L, "kb_repeat"),
                            None,
                            &items,
                            &mut sel,
                        ) {
                            let ms = vals[sel];
                            self.apply_msg(
                                set_keyboard_repeat_interval(ms)
                                    .map(|_| format!("{} → {ms} ms", t(L, "kb_repeat")))
                                    .map_err(|e| e.message),
                            );
                        }
                        drew = true;
                    }
                    if let Some(cur) = st.delay_ms {
                        if drew {
                            ui_kit::hairline(ui);
                        }
                        let (vals, items, mut sel) = ms_combo(cur, &DELAY_PRESETS);
                        if ui_kit::combo_row(
                            ui,
                            Some(ui_icons::Icon::Keyboard),
                            t(L, "kb_delay"),
                            None,
                            &items,
                            &mut sel,
                        ) {
                            let ms = vals[sel];
                            self.apply_msg(
                                set_keyboard_delay(ms)
                                    .map(|_| format!("{} → {ms} ms", t(L, "kb_delay")))
                                    .map_err(|e| e.message),
                            );
                        }
                    }
                });
            }
        }

        ui.add_space(16.0);

        // 鼠标与触控板卡
        match self.panels.pointer.clone() {
            None => {}
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui_kit::section_card(ui, Some(t(L, "mouse_section")), |ui| {
                    let mut drew = false;
                    if let Some(n) = st.natural_scroll {
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Keyboard),
                            t(L, "natural_scroll"),
                            Some(t(L, "natural_scroll_hint")),
                            |ui| {
                                let mut want = n;
                                if ui_kit::switch(ui, &mut want).changed() && want != n {
                                    self.apply_msg(
                                        set_natural_scroll(want)
                                            .map(|_| {
                                                format!("{} → {want}", t(L, "natural_scroll"))
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            },
                        );
                        drew = true;
                    }
                    if let Some(tap) = st.tap_to_click {
                        if drew {
                            ui_kit::hairline(ui);
                        }
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Keyboard),
                            t(L, "tap_to_click"),
                            Some(t(L, "tap_to_click_hint")),
                            |ui| {
                                let mut want = tap;
                                if ui_kit::switch(ui, &mut want).changed() && want != tap {
                                    self.apply_msg(
                                        set_tap_to_click(want)
                                            .map(|_| {
                                                format!("{} → {want}", t(L, "tap_to_click"))
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            },
                        );
                    }
                    if st.speed.is_some() {
                        ui.add_space(10.0);
                        ui.label(theme::muted(t(L, "pointer_speed")));
                        ui.add_space(4.0);
                        let resp = ui.add(
                            egui::Slider::new(&mut self.panels.pointer_speed_slider, -1.0..=1.0)
                                .show_value(true)
                                .fixed_decimals(2),
                        );
                        // 拖动守卫：拖动中轮询回包不回写速度槽
                        self.panels.pointer_dragging = resp.dragged();
                        if resp.drag_stopped()
                            || (resp.changed() && !ui.input(|i| i.pointer.any_down()))
                        {
                            let v = self.panels.pointer_speed_slider;
                            self.apply_msg(
                                set_pointer_speed(v)
                                    .map(|_| format!("{} → {v:.2}", t(L, "pointer_speed")))
                                    .map_err(|e| e.message),
                            );
                        }
                        ui.add_space(4.0);
                        ui.label(theme::dim(t(L, "pointer_speed_hint")));
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ms_combo_injects_current_when_not_preset() {
        // 预设内：不注入，索引直指
        let (vals, _, sel) = ms_combo(30, &REPEAT_PRESETS);
        assert_eq!(vals, REPEAT_PRESETS.to_vec());
        assert_eq!(sel, 1);
        // 预设外：置顶注入并选中
        let (vals, items, sel) = ms_combo(45, &REPEAT_PRESETS);
        assert_eq!(vals[0], 45);
        assert_eq!(sel, 0);
        assert_eq!(items[0], "45 ms");
        assert_eq!(items.len(), REPEAT_PRESETS.len() + 1);
    }
}
