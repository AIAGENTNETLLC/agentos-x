//! 语言与区域（M3 自 main.rs 迁入）：
//! - 语言/键盘布局枚举全部 ComboRow（chip 平铺灭绝）；当前值不在候选表时置顶注入，杜绝假选中。
//! - 语言切换真联动：写 localectl → Settings chrome 即刻跟随 → 软注销（顶栏时钟/菜单随新
//!   会话，自动登录回桌面）；失败上桌「未生效」。
//! - 状态卡人性化（t_locale_name / t_layout_name），会话与系统语言差异提示保留。

use eframe::egui;

use crate::host::{
    curated_locales, language_env_for_locale, locale_session_note,
    request_session_relogin_for_locale, set_system_locale, set_x11_layout,
};
use crate::i18n::{t, t_layout_name, t_locale_name, ui_lang_from_session, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

const LAYOUTS: [&str; 5] = ["cn", "us", "jp", "kr", "gb"];

impl SettingsApp {
    /// 写系统语言 + 本进程 chrome 即刻跟随 + 软注销（会话语言生效的真联动路径）。
    fn apply_system_locale(&mut self, loc: &str) {
        match set_system_locale(loc) {
            Ok(()) => {
                let lang_chain = language_env_for_locale(loc);
                self.ui_lang = ui_lang_from_session(loc, loc, &lang_chain);
                crate::i18n::set_ui_lang(self.ui_lang);
                self.panels.locale_input = loc.to_string();
                self.apply_msg(Ok(t(self.ui_lang, "lang_applied_reopen").to_string()));
                request_session_relogin_for_locale();
            }
            Err(e) => self.apply_msg(Err(e.message)),
        }
    }

    pub(crate) fn ui_region(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.locale.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                // 状态卡：系统语言 / 当前会话 / 键盘布局
                ui_kit::section_card(ui, Some(t(L, "region_section")), |ui| {
                    let mut drew = false;
                    if !st.system_locale.is_empty() {
                        let v = format!(
                            "{} · {}",
                            t_locale_name(L, &st.system_locale),
                            st.system_locale
                        );
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Globe),
                            t(L, "system_language"),
                            None,
                            |ui| {
                                ui.label(
                                    egui::RichText::new(v).color(theme::text()).size(13.0),
                                );
                            },
                        );
                        drew = true;
                    }
                    if !st.lang_env.is_empty() && st.lang_env != st.system_locale {
                        if drew {
                            ui_kit::hairline(ui);
                        }
                        let v = format!("{} · {}", t_locale_name(L, &st.lang_env), st.lang_env);
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::User),
                            t(L, "current_session"),
                            None,
                            |ui| {
                                ui.label(
                                    egui::RichText::new(v).color(theme::text()).size(13.0),
                                );
                            },
                        );
                        drew = true;
                    }
                    if !st.x11_layout.is_empty() {
                        if drew {
                            ui_kit::hairline(ui);
                        }
                        let raw = if st.x11_layout == "(unset)" {
                            t(L, "unset").to_string()
                        } else {
                            st.x11_layout.clone()
                        };
                        let v = format!("{} · {}", t_layout_name(L, &st.x11_layout), raw);
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Keyboard),
                            t(L, "keyboard_layout"),
                            None,
                            |ui| {
                                ui.label(
                                    egui::RichText::new(v).color(theme::text()).size(13.0),
                                );
                            },
                        );
                    }
                    if let Some(note) = locale_session_note(&st.system_locale, &st.lang_env) {
                        ui.add_space(10.0);
                        ui.label(theme::dim(note));
                    }
                });
                ui.add_space(16.0);

                // 系统语言 ComboRow
                ui_kit::section_card(ui, Some(t(L, "system_language")), |ui| {
                    ui.label(theme::dim(t(L, "need_relogin")));
                    ui.add_space(8.0);
                    let mut choices: Vec<String> = if self.panels.locale_choices.is_empty() {
                        curated_locales().iter().map(|s| (*s).to_string()).collect()
                    } else {
                        self.panels.locale_choices.iter().take(12).cloned().collect()
                    };
                    if !st.system_locale.is_empty() && !choices.contains(&st.system_locale) {
                        choices.insert(0, st.system_locale.clone());
                    }
                    let items: Vec<String> = choices.iter().map(|c| t_locale_name(L, c)).collect();
                    let mut sel = choices
                        .iter()
                        .position(|c| *c == st.system_locale)
                        .unwrap_or(usize::MAX);
                    if ui_kit::combo_row(
                        ui,
                        Some(ui_icons::Icon::Globe),
                        t(L, "system_language"),
                        None,
                        &items,
                        &mut sel,
                    ) {
                        let loc = choices[sel].clone();
                        self.apply_system_locale(&loc);
                    }
                });
                ui.add_space(16.0);

                // 键盘布局 ComboRow
                ui_kit::section_card(ui, Some(t(L, "keyboard_layout")), |ui| {
                    let items: Vec<String> = LAYOUTS.iter().map(|l| t_layout_name(L, l)).collect();
                    let mut sel = LAYOUTS
                        .iter()
                        .position(|l| {
                            st.x11_layout == *l || st.x11_layout.starts_with(&format!("{l},"))
                        })
                        .unwrap_or(usize::MAX);
                    if ui_kit::combo_row(
                        ui,
                        Some(ui_icons::Icon::Keyboard),
                        t(L, "keyboard_layout"),
                        None,
                        &items,
                        &mut sel,
                    ) {
                        let layout = LAYOUTS[sel];
                        let label = t_layout_name(L, layout);
                        self.apply_msg(
                            set_x11_layout(layout)
                                .map(|_| {
                                    if L == UiLang::En {
                                        format!("Keyboard layout set to {label}")
                                    } else {
                                        format!("键盘布局已设为{label}")
                                    }
                                })
                                .map_err(|e| e.message),
                        );
                    }
                });
                ui.add_space(16.0);

                // 自定义语言代码（高级）
                ui_kit::section_card(ui, Some(t(L, "other_locale_code")), |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.panels.locale_input)
                                .desired_width(280.0)
                                .hint_text("zh_CN.UTF-8"),
                        );
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, t(L, "apply")).clicked() {
                            let loc = self.panels.locale_input.trim().to_string();
                            self.apply_system_locale(&loc);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(L, "locale_advanced_hint")));
                });
            }
        }
    }
}
