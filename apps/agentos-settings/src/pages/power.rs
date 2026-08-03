//! 电源（M3 自 main.rs 迁入）：
//! - 电池卡：Battery 图标 + summary + accent_progress + kv 行（状态/剩余时间/供电）；
//!   无电池机器（percentage/on_battery 均 None）电池区不显示。
//! - 操作卡：休眠 secondary_button（host::suspend_system）。刷新按钮灭绝（后台轮询供数）。
//! - P3：UPower 状态串（discharging 等）人话化后才上桌。

use eframe::egui;

use crate::host::suspend_system;
use crate::i18n::{t, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

/// 剩余秒数 → (小时, 分钟)（纯函数）。
pub(crate) fn eta_hm(sec: u64) -> (u64, u64) {
    let mins = sec / 60;
    (mins / 60, mins % 60)
}

/// UPower 状态串 → 人话（P3：裸技术串不上桌）。未知串原样回落。
pub(crate) fn power_state_label(lang: UiLang, state: &str) -> String {
    let key = match state.trim().to_ascii_lowercase().as_str() {
        "charging" => "pw_state_charging",
        "discharging" => "pw_state_discharging",
        "fully-charged" | "fully charged" => "pw_state_full",
        "pending-charge" | "pending-discharge" => "pw_state_pending",
        _ => return state.to_string(),
    };
    t(lang, key).to_string()
}

impl SettingsApp {
    pub(crate) fn ui_power(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.power.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                // 无电池机器（台式 AC only）不显示电池区
                let has_battery = st.percentage.is_some() || st.on_battery.is_some();
                if has_battery {
                    ui_kit::section_card(ui, Some(t(L, "battery")), |ui| {
                        ui.horizontal(|ui| {
                            ui_icons::paint(ui, ui_icons::Icon::Battery, 20.0, theme::ACCENT);
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(&st.summary)
                                    .color(theme::text())
                                    .size(15.0)
                                    .strong(),
                            );
                        });
                        if let Some(p) = st.percentage {
                            ui.add_space(12.0);
                            theme::accent_progress(ui, (p as f32 / 100.0).clamp(0.0, 1.0));
                            ui.add_space(4.0);
                            let batt = if L == UiLang::En {
                                format!("Charge {p}%")
                            } else {
                                format!("电量 {p}%")
                            };
                            ui.label(theme::dim(batt));
                        }
                        ui.add_space(10.0);
                        ui_kit::hairline(ui);
                        ui.add_space(6.0);
                        if !st.state.is_empty() {
                            theme::kv_row(ui, t(L, "status"), power_state_label(L, &st.state));
                        }
                        if let Some(sec) = st.time_to_empty_sec {
                            let (h, m) = eta_hm(sec);
                            let eta = if L == UiLang::En {
                                if h > 0 {
                                    format!("{h} h {m} min")
                                } else {
                                    format!("{m} min")
                                }
                            } else if h > 0 {
                                format!("{h} 小时 {m} 分")
                            } else {
                                format!("{m} 分钟")
                            };
                            theme::kv_row(ui, t(L, "pw_time_remain"), eta);
                        }
                        if let Some(ob) = st.on_battery {
                            theme::kv_row(
                                ui,
                                t(L, "pw_source"),
                                if ob { t(L, "battery") } else { t(L, "ac_power") },
                            );
                        }
                    });
                    ui.add_space(16.0);
                }
                ui_kit::section_card(ui, Some(t(L, "power_actions")), |ui| {
                    ui.label(theme::muted(t(L, "pw_suspend_hint")));
                    ui.add_space(10.0);
                    if theme::secondary_button(ui, t(L, "suspend_now")).clicked() {
                        self.apply_msg(
                            suspend_system()
                                .map(|_| {
                                    if L == UiLang::En {
                                        "Suspend requested".into()
                                    } else {
                                        "已请求 suspend".into()
                                    }
                                })
                                .map_err(|e| e.message),
                        );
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
    fn eta_splits_hours_and_minutes() {
        assert_eq!(eta_hm(9000), (2, 30));
        assert_eq!(eta_hm(2700), (0, 45));
        assert_eq!(eta_hm(30), (0, 0));
    }

    #[test]
    fn power_state_humanized_bilingual() {
        assert_eq!(power_state_label(UiLang::Zh, "discharging"), "放电中");
        assert_eq!(power_state_label(UiLang::En, "charging"), "Charging");
        assert_eq!(power_state_label(UiLang::Zh, "fully-charged"), "已充满");
        // 未知串原样回落（不造空文案）
        assert_eq!(power_state_label(UiLang::En, "mystery"), "mystery");
    }
}
