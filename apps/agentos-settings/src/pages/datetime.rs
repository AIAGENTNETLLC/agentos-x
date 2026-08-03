//! 日期与时间（M3 自 main.rs 迁入）：
//! - Hero 实时时钟：localtime_r 非阻塞系统调用直读（非子进程/DBus 探测，E-9 合规），
//!   页激活期每 500ms 重绘一次，秒针真跳；取不到时回落轮询缓存串。
//! - 自动对时换真 Switch（set_ntp）；时区换 ComboRow（人性化名 + IANA 双显，当前时区不在
//!   常用表时置顶注入，杜绝假选中）；自定义时区输入保留（失败上桌「未生效」横幅）。

use eframe::egui;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::host::{curated_timezones, set_ntp, set_timezone, timezone_display_name};
use crate::i18n::{t, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

/// libc tm（glibc / Darwin 64 位同布局）。只读本地墙钟字段。
#[repr(C)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: i64,
    tm_zone: *const std::ffi::c_char,
}

extern "C" {
    fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
}

/// 本地墙钟 (年, 月1-12, 日, 时, 分, 秒, 星期0=日)。
/// 非阻塞（内核时间 + libc 时区缓存），不是 E-9 禁止的子进程/DBus 探测。
fn local_wall_clock() -> Option<(i32, i32, i32, i32, i32, i32, i32)> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    let mut tm: Tm = unsafe { std::mem::zeroed() };
    let out = unsafe { localtime_r(&secs, &mut tm) };
    if out.is_null() {
        return None;
    }
    Some((
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        tm.tm_wday,
    ))
}

fn wday_key(wday: i32) -> &'static str {
    match wday {
        0 => "wday_0",
        1 => "wday_1",
        2 => "wday_2",
        3 => "wday_3",
        4 => "wday_4",
        5 => "wday_5",
        _ => "wday_6",
    }
}

/// (HH:MM:SS, 双语日期行)；不可用时 None（调用方回落轮询串）。
fn clock_strings(lang: UiLang) -> Option<(String, String)> {
    let (y, mo, d, h, mi, s, wd) = local_wall_clock()?;
    let clock = format!("{h:02}:{mi:02}:{s:02}");
    let date = if lang == UiLang::En {
        format!("{} · {y}-{mo:02}-{d:02}", t(lang, wday_key(wd)))
    } else {
        format!("{y} 年 {mo} 月 {d} 日 · {}", t(lang, wday_key(wd)))
    };
    Some((clock, date))
}

impl SettingsApp {
    pub(crate) fn ui_datetime(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.datetime.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                // Hero 实时时钟
                ui_kit::section_card(ui, None, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui_icons::paint(ui, ui_icons::Icon::Clock, 44.0, theme::ACCENT);
                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            ui.add_space(4.0);
                            match clock_strings(L) {
                                Some((clock, date)) => {
                                    ui.label(
                                        egui::RichText::new(clock)
                                            .color(theme::text())
                                            .size(28.0)
                                            .strong(),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(theme::muted(date));
                                }
                                None => {
                                    // 回落：轮询缓存串（timedatectl 原文）
                                    ui.label(
                                        egui::RichText::new(&st.local_time)
                                            .color(theme::text())
                                            .size(15.0)
                                            .strong(),
                                    );
                                }
                            }
                            let tz_line = if st.time_zone.is_empty() {
                                t(L, "unset").to_string()
                            } else {
                                format!(
                                    "{} · {}",
                                    timezone_display_name(&st.time_zone),
                                    st.time_zone
                                )
                            };
                            ui.label(theme::dim(tz_line));
                        });
                    });
                });
                // 秒针重绘（仅本页激活时才会执行到这里）
                ui.ctx().request_repaint_after(Duration::from_millis(500));
                ui.add_space(16.0);

                // 自动对时 + 世界时
                ui_kit::section_card(ui, Some(t(L, "datetime_section")), |ui| {
                    let mut drew = false;
                    if let Some(n) = st.ntp {
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Clock),
                            t(L, "auto_time"),
                            Some(t(L, "auto_time_hint")),
                            |ui| {
                                let mut want = n;
                                if ui_kit::switch(ui, &mut want).changed() && want != n {
                                    self.apply_msg(
                                        set_ntp(want)
                                            .map(|_| {
                                                if want {
                                                    t(L, "ntp_on_ok").to_string()
                                                } else {
                                                    t(L, "ntp_off_ok").to_string()
                                                }
                                            })
                                            .map_err(|e| e.message),
                                    );
                                }
                            },
                        );
                        drew = true;
                    }
                    if !st.universal_time.is_empty() {
                        if drew {
                            ui_kit::hairline(ui);
                        }
                        ui_kit::list_row(
                            ui,
                            Some(ui_icons::Icon::Globe),
                            t(L, "utc_time"),
                            None,
                            |ui| {
                                ui.label(
                                    egui::RichText::new(&st.universal_time)
                                        .color(theme::text())
                                        .size(13.0),
                                );
                            },
                        );
                    }
                });
                ui.add_space(16.0);

                // 时区 ComboRow（当前时区不在常用表时置顶注入）
                ui_kit::section_card(ui, Some(t(L, "timezone")), |ui| {
                    let curated = curated_timezones();
                    let mut tz_ids: Vec<&str> = curated.iter().map(|(tz, _)| *tz).collect();
                    if !st.time_zone.is_empty() && !tz_ids.contains(&st.time_zone.as_str()) {
                        tz_ids.insert(0, st.time_zone.as_str());
                    }
                    let items: Vec<String> = tz_ids
                        .iter()
                        .map(|tz| format!("{} · {}", timezone_display_name(tz), tz))
                        .collect();
                    let mut sel = tz_ids
                        .iter()
                        .position(|tz| *tz == st.time_zone)
                        .unwrap_or(usize::MAX);
                    if ui_kit::combo_row(
                        ui,
                        Some(ui_icons::Icon::Globe),
                        t(L, "timezone"),
                        None,
                        &items,
                        &mut sel,
                    ) {
                        let tz = tz_ids[sel].to_string();
                        self.panels.timezone_input = tz.clone();
                        self.apply_msg(
                            set_timezone(&tz)
                                .map(|_| {
                                    format!("{}{}", t(L, "tz_set_ok"), timezone_display_name(&tz))
                                })
                                .map_err(|e| e.message),
                        );
                    }
                });
                ui.add_space(16.0);

                // 自定义时区（高级，失败上桌）
                ui_kit::section_card(ui, Some(t(L, "custom_tz")), |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.panels.timezone_input)
                                .desired_width(280.0)
                                .hint_text("Asia/Shanghai"),
                        );
                        ui.add_space(8.0);
                        if theme::secondary_button(ui, t(L, "apply")).clicked() {
                            let tz = self.panels.timezone_input.trim().to_string();
                            self.apply_msg(
                                set_timezone(&tz)
                                    .map(|_| {
                                        format!(
                                            "{}{}",
                                            t(L, "tz_set_ok"),
                                            timezone_display_name(&tz)
                                        )
                                    })
                                    .map_err(|e| e.message),
                            );
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(theme::dim(t(L, "tz_hint")));
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wday_key_maps_full_week() {
        assert_eq!(wday_key(0), "wday_0");
        assert_eq!(wday_key(6), "wday_6");
        assert_eq!(wday_key(99), "wday_6");
    }

    #[test]
    fn wall_clock_available_on_unix() {
        // 开发机/目标机均为 unix；取不到只能视为环境异常
        let (y, mo, d, h, mi, s, wd) = local_wall_clock().expect("localtime_r must succeed");
        assert!(y >= 2024);
        assert!((1..=12).contains(&mo));
        assert!((1..=31).contains(&d));
        assert!(h < 24 && mi < 60 && s < 60);
        assert!((0..=6).contains(&wd));
    }
}
