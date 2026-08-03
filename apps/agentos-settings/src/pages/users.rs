//! 用户（M3 自 main.rs 迁入 + i18n 补齐）：
//! - 当前会话卡：用户名/uid + AccountsService 可用性 pill + 修改密码入口（passwd 终端流，
//!   无显示会话时后端诚实报错上桌「未生效」）。
//! - 本机登录用户列表（list_row + 发丝线）；空态 EmptyState，禁死空白。
//! - P3：后端名不上桌（AccountsService 可用性以状态 pill 表达）。

use eframe::egui;

use crate::host::request_password_change;
use crate::i18n::t;
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_users(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.users.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                // 当前会话
                ui_kit::section_card(ui, Some(t(L, "users_session")), |ui| {
                    let uid_sub = format!("uid {}", st.current_uid);
                    ui_kit::list_row(
                        ui,
                        Some(ui_icons::Icon::User),
                        &st.current_user,
                        Some(&uid_sub),
                        |ui| {
                            if theme::secondary_button(ui, t(L, "users_change_pwd")).clicked() {
                                self.apply_msg(
                                    request_password_change().map_err(|e| e.message),
                                );
                            }
                        },
                    );
                    ui_kit::hairline(ui);
                    ui_kit::list_row(
                        ui,
                        Some(ui_icons::Icon::Info),
                        "AccountsService",
                        None,
                        |ui| {
                            theme::status_pill(
                                ui,
                                if st.accounts_service {
                                    t(L, "available")
                                } else {
                                    t(L, "not_detected")
                                },
                                st.accounts_service,
                            );
                        },
                    );
                });
                ui.add_space(16.0);

                // 本机登录用户
                ui_kit::section_card(ui, Some(t(L, "users_local")), |ui| {
                    if st.human_users.is_empty() {
                        ui_kit::empty_state(
                            ui,
                            ui_icons::Icon::User,
                            t(L, "users_empty_title"),
                            t(L, "users_empty_body"),
                            None,
                        );
                    } else {
                        let last = st.human_users.len() - 1;
                        for (i, u) in st.human_users.iter().enumerate() {
                            let sub = format!("uid {} · {}", u.uid, u.shell);
                            ui_kit::list_row(
                                ui,
                                Some(ui_icons::Icon::User),
                                &u.name,
                                Some(&sub),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(&u.home)
                                            .color(theme::text_muted())
                                            .size(12.0)
                                            .family(egui::FontFamily::Monospace),
                                    );
                                },
                            );
                            if i != last {
                                ui_kit::hairline(ui);
                            }
                        }
                    }
                });
            }
        }
    }
}
