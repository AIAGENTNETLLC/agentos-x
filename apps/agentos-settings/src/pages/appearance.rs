//! 外观（M3 自 main.rs 迁入）：
//! - 浅色/深色/跟随系统三卡大预览：每卡画迷你窗口缩略（浅卡白底深字、深卡深底浅字、
//!   跟随系统卡左右对半）；选中卡 ACCENT 描边，点击走既有 set_color_scheme + pending_chrome
//!   联动（整窗 chrome 真跟随，非 toast 假联动）。
//! - 零裸色值铁律：预览色一律 `tokens_for(ChromeMode::{Light,Dark})` 取令牌，不写色值字面量。

use eframe::egui::{self, CursorIcon, Sense, Stroke, Vec2};

use crate::host::{
    scheme_to_chrome_mode, set_color_scheme, set_wallpaper, wallpaper_display_name,
    ChromeMode as HostChromeMode, ColorScheme,
};
use crate::i18n::t;
use crate::theme::{self, ChromeMode, Tokens};
use crate::ui_icons;
use crate::ui_kit;
use crate::SettingsApp;

/// 迷你窗口缩略：标题条 + 两点内容行，全部按给定令牌上色。
fn paint_mini_window(p: &egui::Painter, rect: egui::Rect, tk: Tokens) {
    p.rect_filled(rect, 8.0, tk.canvas);
    // 标题条（仅上沿圆角）
    let bar = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + 14.0));
    p.rect_filled(
        bar,
        egui::Rounding {
            nw: 8.0,
            ne: 8.0,
            sw: 0.0,
            se: 0.0,
        },
        tk.panel_elevated,
    );
    for i in 0..3 {
        p.circle_filled(
            egui::pos2(rect.min.x + 10.0 + i as f32 * 8.0, rect.min.y + 7.0),
            2.0,
            tk.text_dim,
        );
    }
    // 内容行（深字一行 + 浅字一行，模拟窗口文字）
    let l1 = egui::Rect::from_min_size(
        rect.min + Vec2::new(10.0, 24.0),
        Vec2::new(rect.width() * 0.55, 4.0),
    );
    p.rect_filled(l1, 2.0, tk.text);
    let l2 = egui::Rect::from_min_size(
        rect.min + Vec2::new(10.0, 34.0),
        Vec2::new(rect.width() * 0.38, 4.0),
    );
    p.rect_filled(l2, 2.0, tk.text_muted);
    p.rect_stroke(rect, 8.0, Stroke::new(1.0, tk.border_soft));
}

/// 预览缩略分发：浅 / 深 / 左右对半（跟随系统）。
fn paint_scheme_preview(p: &egui::Painter, rect: egui::Rect, scheme: ColorScheme) {
    let lt = theme::tokens_for(ChromeMode::Light);
    let dk = theme::tokens_for(ChromeMode::Dark);
    match scheme {
        ColorScheme::PreferLight => paint_mini_window(p, rect, lt),
        ColorScheme::PreferDark => paint_mini_window(p, rect, dk),
        ColorScheme::Default => {
            let left = egui::Rect::from_min_max(rect.min, egui::pos2(rect.center().x, rect.max.y));
            let right =
                egui::Rect::from_min_max(egui::pos2(rect.center().x, rect.min.y), rect.max);
            paint_mini_window(&p.with_clip_rect(left), rect, lt);
            paint_mini_window(&p.with_clip_rect(right), rect, dk);
            // 中缝 + 外描边（两半各自描边会叠双线，这里统一补一道）
            let cur = theme::tokens_for(theme::current_chrome());
            p.vline(
                rect.center().x,
                rect.top() + 3.0..=rect.bottom() - 3.0,
                Stroke::new(1.0, cur.border),
            );
            p.rect_stroke(rect, 8.0, Stroke::new(1.0, cur.border_soft));
        }
    }
}

/// 方案大预览卡：缩略窗 + 图标文案；选中 ACCENT 描边，hover 抬升反馈。
fn scheme_card(
    ui: &mut egui::Ui,
    width: f32,
    label: &str,
    icon: ui_icons::Icon,
    scheme: ColorScheme,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 132.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let tk = theme::tokens_for(theme::current_chrome());
        let stroke = if selected {
            Stroke::new(2.0, theme::ACCENT)
        } else if resp.hovered() {
            Stroke::new(1.0, tk.border)
        } else {
            Stroke::new(1.0, tk.border_soft)
        };
        let fill = if resp.hovered() && !selected {
            tk.panel_elevated
        } else {
            tk.panel
        };
        ui.painter().rect(rect, 12.0, fill, stroke);
        let pv = egui::Rect::from_min_max(
            rect.min + Vec2::new(14.0, 12.0),
            egui::pos2(rect.max.x - 14.0, rect.min.y + 76.0),
        );
        paint_scheme_preview(ui.painter(), pv, scheme);
        // 图标 + 文案整体居中
        let text_color = if selected { tk.text } else { tk.text_muted };
        let g = ui.fonts(|f| {
            f.layout_no_wrap(
                label.to_string(),
                egui::FontId::proportional(13.0),
                text_color,
            )
        });
        let label_y = rect.min.y + 104.0;
        let total_w = 18.0 + 6.0 + g.size().x;
        let x0 = rect.center().x - total_w / 2.0;
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(x0 + 9.0, label_y),
            Vec2::splat(18.0),
        );
        let icon_color = if selected { theme::ACCENT } else { tk.text_muted };
        ui_icons::paint_at(ui.painter(), icon_rect, icon, icon_color);
        ui.painter().galley(
            egui::pos2(x0 + 24.0, label_y - g.size().y / 2.0),
            g,
            text_color,
        );
    }
    resp
}

/// 壁纸库卡：168×94 圆角缩略 + 卡下名称；选中 ACCENT 描边 + 右下 mint 勾徽章。
fn wallpaper_card(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    name: &str,
    current: bool,
) -> egui::Response {
    let tk = theme::tokens_for(theme::current_chrome());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(168.0, 114.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let img_rect = egui::Rect::from_min_size(rect.min, Vec2::new(168.0, 94.0));
        match tex {
            Some(t) => {
                ui.put(
                    img_rect,
                    egui::Image::new(egui::load::SizedTexture::new(t.id(), img_rect.size()))
                        .rounding(10.0),
                );
            }
            None => {
                // 解码失败占位：不发空卡骗人（P 系诚实纪律）
                ui.painter().rect_filled(img_rect, 10.0, tk.panel_elevated);
                ui_icons::paint_at(
                    ui.painter(),
                    egui::Rect::from_center_size(img_rect.center(), Vec2::splat(24.0)),
                    ui_icons::Icon::Appearance,
                    tk.text_dim,
                );
            }
        }
        let stroke = if current {
            Stroke::new(2.0, theme::ACCENT)
        } else if resp.hovered() {
            Stroke::new(1.0, tk.border)
        } else {
            Stroke::new(1.0, tk.border_soft)
        };
        ui.painter().rect_stroke(img_rect, 10.0, stroke);
        if current {
            let badge = egui::Rect::from_center_size(
                img_rect.right_bottom() - Vec2::splat(17.0),
                Vec2::splat(18.0),
            );
            ui.painter().circle_filled(badge.center(), 9.0, theme::ACCENT);
            ui_icons::paint_at(ui.painter(), badge, ui_icons::Icon::Check, theme::ACCENT_ON);
        }
        let name_color = if current { tk.text } else { tk.text_muted };
        ui.painter().text(
            egui::pos2(rect.center().x, img_rect.max.y + 12.0),
            egui::Align2::CENTER_CENTER,
            name,
            egui::FontId::proportional(11.0),
            name_color,
        );
    }
    resp
}

impl SettingsApp {
    pub(crate) fn ui_appearance(&mut self, ui: &mut egui::Ui) {
        let L = self.ui_lang;
        match self.panels.appearance.clone() {
            None => self.loading(ui),
            Some(Err(e)) => self.show_err(ui, &e),
            Some(Ok(st)) => {
                ui_kit::section_card(ui, Some(t(L, "appearance_mode")), |ui| {
                    ui.label(theme::muted(&st.summary));
                    ui.add_space(12.0);
                    // 三张等宽大预览卡（宽度在 horizontal 外取，避免逐卡收缩）
                    let cw = ((ui.available_width() - 24.0) / 3.0).max(100.0);
                    ui.horizontal(|ui| {
                        for (scheme, label, icon) in [
                            (ColorScheme::PreferLight, t(L, "light"), ui_icons::Icon::Sun),
                            (ColorScheme::PreferDark, t(L, "dark"), ui_icons::Icon::Moon),
                            (
                                ColorScheme::Default,
                                t(L, "follow_system"),
                                ui_icons::Icon::Appearance,
                            ),
                        ] {
                            let selected = st.color_scheme == Some(scheme);
                            if scheme_card(ui, cw, label, icon, scheme, selected).clicked()
                                && !selected
                            {
                                let mode = match scheme_to_chrome_mode(Some(scheme)) {
                                    HostChromeMode::Light => ChromeMode::Light,
                                    HostChromeMode::Dark => ChromeMode::Dark,
                                };
                                match set_color_scheme(scheme) {
                                    Ok(()) => {
                                        // 真联动：host 写入成功 + 整窗 chrome 跟随
                                        self.pending_chrome = Some(mode);
                                        self.apply_msg(Ok(format!(
                                            "{}{}",
                                            t(L, "appearance_switched"),
                                            label
                                        )));
                                    }
                                    Err(e) => self.apply_msg(Err(e.message)),
                                }
                            }
                            ui.add_space(12.0);
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(theme::dim(t(L, "appearance_hint")));
                });

                // F3：壁纸库（缩略图网格；数据随 Appearance 轮询保活；点击即应用 + 回读校验）
                ui.add_space(16.0);
                ui_kit::section_card(ui, Some(t(L, "wallpaper_section")), |ui| {
                    if st.wallpapers.is_empty() {
                        ui.label(theme::muted(t(L, "wallpaper_none")));
                    } else {
                        // 缺失纹理一次性上传（worker 已解码，这里仅 GPU 上传，之后逐帧复用）
                        let ctx = ui.ctx().clone();
                        for (path, th) in &st.thumbs {
                            if !self.wp_tex.contains_key(path) {
                                let img = egui::ColorImage::from_rgba_unmultiplied(
                                    [th.w as usize, th.h as usize],
                                    &th.rgba,
                                );
                                let tex = ctx.load_texture(
                                    format!("wp:{path}"),
                                    img,
                                    egui::TextureOptions::LINEAR,
                                );
                                self.wp_tex.insert(path.clone(), tex);
                            }
                        }
                        let current = st.wallpaper.clone();
                        let gap = 12.0;
                        let cw = 168.0;
                        let cols = (((ui.available_width() + gap) / (cw + gap)).floor().max(1.0))
                            as usize;
                        for chunk in st.wallpapers.chunks(cols.max(1)) {
                            ui.horizontal(|ui| {
                                for path in chunk {
                                    let name = wallpaper_display_name(path);
                                    let is_cur = !current.is_empty() && *path == current;
                                    let tex = self.wp_tex.get(path);
                                    let resp = wallpaper_card(ui, tex, &name, is_cur);
                                    if resp.clicked() && !is_cur {
                                        match set_wallpaper(path) {
                                            Ok(()) => self.apply_msg(Ok(format!(
                                                "{} · {}",
                                                t(L, "wallpaper_set"),
                                                name
                                            ))),
                                            Err(e) => self.apply_msg(Err(e.message)),
                                        }
                                    }
                                    ui.add_space(gap);
                                }
                            });
                            ui.add_space(gap);
                        }
                        ui.label(theme::dim(t(L, "wallpaper_hint")));
                    }
                });
            }
        }
    }
}
