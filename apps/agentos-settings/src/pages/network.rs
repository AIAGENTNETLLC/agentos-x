//! 网络（M2 自 main.rs 迁入 + P4/P5 修复）：
//! - P4-a：头部 pill 只放短状态（开/已连接/未连接），长 summary 降副题灰字行，互不压字。
//! - P5：Wi-Fi / 网络总开关换真 Switch（开→关一拨，不再两个按钮猜状态）。
//! - 附近 Wi-Fi 行：分档信号格 + 锁形 + 连接态 pill（数据由 Poller::WifiList 10s 轮询供给）。

use eframe::egui;

use crate::host::{
    connection_down, connection_up, device_display_state, is_product_network_device,
    net_short_status, set_networking_enabled, set_wifi_enabled, signal_level, wifi_rescan,
    NetShort,
};
use crate::i18n::{t, UiLang};
use crate::theme;
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

impl SettingsApp {
    pub(crate) fn ui_network(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.network.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title(t(L, "net_status")));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // P4-a：pill 只放 2-4 字短状态，杜绝与标题互压
                            let (key, on) = match net_short_status(&st) {
                                NetShort::Disabled => ("net_pill_disabled", false),
                                NetShort::Online => ("net_pill_online", true),
                                NetShort::Offline => ("net_pill_offline", false),
                            };
                            theme::status_pill(ui, t(L, key), on);
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(theme::dim(&st.summary));
                    ui.add_space(8.0);
                    if let Some(w) = st.wifi_enabled {
                        theme::setting_row(ui, t(L, "wifi_row"), t(L, "wifi_hint"), |ui| {
                            let mut want = w;
                            if ui_kit::switch(ui, &mut want).changed() && want != w {
                                self.apply_msg(
                                    set_wifi_enabled(want)
                                        .map(|_| {
                                            if L == UiLang::En {
                                                if want { "Wi‑Fi turned on".into() } else { "Wi‑Fi turned off".into() }
                                            } else if want {
                                                "已打开 Wi‑Fi".into()
                                            } else {
                                                "已关闭 Wi‑Fi".into()
                                            }
                                        })
                                        .map_err(|e| e.message),
                                );
                            }
                        });
                        ui.add_space(8.0);
                    }
                    if let Some(n) = st.networking_enabled {
                        theme::setting_row(ui, t(L, "net_master"), t(L, "net_master_hint"), |ui| {
                            let mut want = n;
                            if ui_kit::switch(ui, &mut want).changed() && want != n {
                                self.apply_msg(
                                    set_networking_enabled(want)
                                        .map(|_| {
                                            if L == UiLang::En {
                                                if want { "Networking on".into() } else { "Networking off".into() }
                                            } else if want {
                                                "已打开网络".into()
                                            } else {
                                                "已关闭全部网络".into()
                                            }
                                        })
                                        .map_err(|e| e.message),
                                );
                            }
                        });
                    }
                });
                // Nearby Wi‑Fi first (product): must be above fold — lo/p2p device
                // rows previously pushed this section out of a 720p window.
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::section_title(t(L, "nearby_wifi")));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::secondary_button(ui, t(L, "scan_wifi")).clicked() {
                                // rescan 成功后由 apply_outcome 即刻 kick WifiList 重采（UI 线程零探测）
                                self.apply_msg(
                                    wifi_rescan()
                                        .map(|_| t(L, "wifi_scan_ok").to_string())
                                        .map_err(|e| e.message),
                                );
                            }
                        });
                    });
                    ui.add_space(8.0);
                    match &self.panels.wifi_list {
                        None => {
                            ui.label(theme::muted(t(L, "wifi_reading")));
                        }
                        Some(Err(e)) => {
                            let prefix = if L == UiLang::En {
                                "Wi‑Fi list unavailable"
                            } else {
                                "无线列表不可用"
                            };
                            ui.label(theme::dim(format!("{prefix} · {e}")));
                        }
                        Some(Ok(aps)) if aps.is_empty() => {
                            ui.label(theme::muted(t(L, "wifi_empty")));
                        }
                        Some(Ok(aps)) => {
                            for ap in aps.iter().take(10) {
                                let title = if ap.ssid.is_empty() {
                                    t(L, "hidden_ssid").to_string()
                                } else {
                                    ap.ssid.clone()
                                };
                                let secured = !ap.security.is_empty();
                                let sub = if secured {
                                    ap.security.clone()
                                } else {
                                    t(L, "wifi_open").to_string()
                                };
                                let level = signal_level(&ap.signal);
                                let in_use = ap.in_use;
                                ui_kit::list_row(
                                    ui,
                                    Some(ui_icons::Icon::Wifi),
                                    &title,
                                    Some(&sub),
                                    |ui| {
                                        // right_to_left：先加的在最右 → 视觉序 锁 · 信号格 · 连接态
                                        if in_use {
                                            theme::status_pill(ui, t(L, "in_use"), true);
                                        }
                                        ui_icons::paint_signal(
                                            ui,
                                            level,
                                            16.0,
                                            theme::text(),
                                            theme::tokens_for(self.chrome_mode).border_soft,
                                        );
                                        if secured {
                                            ui_icons::paint(
                                                ui,
                                                ui_icons::Icon::Lock,
                                                13.0,
                                                theme::text_muted(),
                                            );
                                        }
                                    },
                                );
                                ui_kit::hairline(ui);
                            }
                        }
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "net_devices")));
                    ui.add_space(10.0);
                    let devices: Vec<_> = st
                        .devices
                        .iter()
                        .filter(|d| is_product_network_device(d))
                        .collect();
                    if devices.is_empty() {
                        ui.label(theme::muted(if L == UiLang::En {
                            "No network devices"
                        } else {
                            "无网络设备"
                        }));
                    }
                    for d in devices {
                        let shown_raw = device_display_state(st.wifi_enabled, d);
                        let shown = if L == UiLang::En {
                            match shown_raw.as_str() {
                                "已连接" => t(L, "connected").to_string(),
                                "未连接" => t(L, "disconnected").to_string(),
                                "无线已关闭" => "Wi‑Fi off".into(),
                                "接口未就绪（无法扫描）" => "Not ready (cannot scan)".into(),
                                other => other.to_string(),
                            }
                        } else {
                            shown_raw.clone()
                        };
                        let (icon, dtype_label) = if d.dtype.eq_ignore_ascii_case("wifi")
                            || d.dtype == "802-11-wireless"
                        {
                            (ui_icons::Icon::Wifi, t(L, "wireless"))
                        } else if d.dtype.eq_ignore_ascii_case("ethernet") {
                            (ui_icons::Icon::Ethernet, t(L, "wired"))
                        } else if d.dtype.eq_ignore_ascii_case("loopback") {
                            (ui_icons::Icon::Dot, t(L, "loopback"))
                        } else {
                            (ui_icons::Icon::Dot, d.dtype.as_str())
                        };
                        let conn_line = if !d.connection.is_empty() && d.connection != "--" {
                            let conn_l = if L == UiLang::En { "Link" } else { "连接" };
                            Some(format!("{conn_l} · {}", d.connection))
                        } else {
                            None
                        };
                        let subtitle = match &conn_line {
                            Some(c) => format!("{dtype_label} · {c}"),
                            None => dtype_label.to_string(),
                        };
                        ui_kit::list_row(ui, Some(icon), &d.name, Some(&subtitle), |ui| {
                            let ok = shown_raw == "已连接";
                            theme::status_pill(ui, &shown, ok);
                        });
                        ui_kit::hairline(ui);
                    }
                });
                ui.add_space(14.0);
                theme::card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::section_title(t(L, "saved_connections")));
                    ui.add_space(8.0);
                    if st.connections.is_empty() {
                        ui.label(theme::muted(t(L, "no_saved_nets")));
                    } else {
                        for c in st.connections.iter().take(12) {
                            let name = c.name.clone();
                            let active = !c.device.is_empty() && c.device != "--";
                            let kind = if c.ctype.contains("wireless") || c.ctype == "802-11-wireless"
                            {
                                t(L, "wireless")
                            } else if c.ctype.contains("ethernet") {
                                t(L, "wired")
                            } else {
                                c.ctype.as_str()
                            };
                            let inactive = t(L, "inactive");
                            theme::setting_row(
                                ui,
                                &name,
                                &format!(
                                    "{} · {}",
                                    kind,
                                    if active { c.device.as_str() } else { inactive }
                                ),
                                |ui| {
                                    if active {
                                        if theme::secondary_button(ui, t(L, "disconnect")).clicked()
                                        {
                                            self.apply_msg(
                                                connection_down(&name)
                                                    .map(|_| {
                                                        if L == UiLang::En {
                                                            format!("Disconnected {name}")
                                                        } else {
                                                            format!("已断开 {name}")
                                                        }
                                                    })
                                                    .map_err(|e| e.message),
                                            );
                                        }
                                    } else if theme::primary_button(ui, t(L, "connect"), true)
                                        .clicked()
                                    {
                                        self.apply_msg(
                                            connection_up(&name)
                                                .map(|_| {
                                                    if L == UiLang::En {
                                                        format!("Connected {name}")
                                                    } else {
                                                        format!("已连接 {name}")
                                                    }
                                                })
                                                .map_err(|e| e.message),
                                        );
                                    }
                                },
                            );
                            ui.add_space(6.0);
                        }
                    }
                });
            }
        }
    }
}
