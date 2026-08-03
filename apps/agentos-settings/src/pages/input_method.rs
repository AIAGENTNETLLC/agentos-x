//! 输入法（M3 自 main.rs 迁入 + i18n 补齐 + P3 人性化）：
//! - 引擎内部名（agentos-ime-set / gsd 等）不再上桌；输入源走 input_source_key → 人话
//!   （host 出 key、UI 翻译，同声音页 sink 纪律），未知源回落原始 label。
//! - 当前源状态行 + 源列表行尾「切换」；空态 EmptyState 引导，禁死空白。

use eframe::egui;

use crate::host::{input_source_key, set_current_input_source, InputSource};
use crate::i18n::{t, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

/// 人话源名：key 命中走 i18n，未知回落原始 label（不造空文案）。
fn source_label(lang: UiLang, src: &InputSource) -> String {
    match input_source_key(src) {
        "ime_src_other" => src.label(),
        key => t(lang, key).to_string(),
    }
}

impl SettingsApp {
    pub(crate) fn ui_input_method(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.input_method.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                // 当前输入源状态卡
                ui_kit::section_card(ui, Some(t(L, "im_section")), |ui| {
                    let cur_label = st
                        .current_index
                        .and_then(|i| st.sources.get(i))
                        .map(|s| source_label(L, s))
                        .unwrap_or_else(|| "—".into());
                    ui_kit::list_row(
                        ui,
                        Some(ui_icons::Icon::InputMethod),
                        t(L, "im_current"),
                        None,
                        |ui| {
                            ui.label(
                                egui::RichText::new(cur_label)
                                    .color(theme::text())
                                    .size(13.0),
                            );
                        },
                    );
                    ui.add_space(8.0);
                    ui.label(theme::dim(t(L, "im_hint")));
                });
                ui.add_space(16.0);

                // 输入源列表
                ui_kit::section_card(ui, Some(t(L, "im_sources")), |ui| {
                    if st.sources.is_empty() {
                        ui_kit::empty_state(
                            ui,
                            ui_icons::Icon::InputMethod,
                            t(L, "im_empty_title"),
                            t(L, "im_empty_body"),
                            None,
                        );
                    } else {
                        let last = st.sources.len() - 1;
                        for (idx, src) in st.sources.iter().enumerate() {
                            let active = st.current_index == Some(idx);
                            let title = source_label(L, src);
                            let helper = if active {
                                t(L, "im_active_hint")
                            } else {
                                t(L, "im_click_hint")
                            };
                            ui_kit::list_row(
                                ui,
                                Some(ui_icons::Icon::InputMethod),
                                &title,
                                Some(helper),
                                |ui| {
                                    if active {
                                        theme::status_pill(ui, t(L, "im_current"), true);
                                    } else if theme::secondary_button(ui, t(L, "im_switch"))
                                        .clicked()
                                    {
                                        self.apply_msg(
                                            set_current_input_source(idx)
                                                .map(|_| {
                                                    format!("{} · {title}", t(L, "im_switch"))
                                                })
                                                .map_err(|e| e.message),
                                        );
                                    }
                                },
                            );
                            if idx != last {
                                ui_kit::hairline(ui);
                            }
                        }
                    }
                });
            }
        }
    }
}
