//! AgentOS X Settings visual system — whole-window chrome follows host appearance.
//! Brand: accent `#3DF59A` (COLOR_SYSTEM). Dark canvas `#0C0B0A`; light warm panels.

use eframe::egui::{self, Color32, Frame, Margin, RichText, Rounding, Sense, Stroke, Ui, Vec2};
use std::cell::Cell;

pub const ACCENT: Color32 = Color32::from_rgb(0x3D, 0xF5, 0x9A);
pub const ACCENT_ON: Color32 = Color32::from_rgb(0x1D, 0x1D, 0x1F);
pub const DANGER: Color32 = Color32::from_rgb(0xEF, 0x6F, 0x2E);
pub const WARN: Color32 = Color32::from_rgb(0xEF, 0x6F, 0x2E);
pub const SIDEBAR_W: f32 = 248.0;

// ---- AgentOS 设计语言 v1 · 字号阶梯（tokens 2.0）----
pub const FS_AUX: f32 = 11.0; // 辅助小字
pub const FS_BODY: f32 = 13.0; // 正文
pub const FS_ROW_TITLE: f32 = 15.0; // 行/节标题
pub const FS_PAGE_TITLE: f32 = 20.0; // 页标题
pub const FS_HERO: f32 = 28.0; // 门面大数（总览页版本号）

// ---- 间距 4 基数栅格 ----
pub const SP1: f32 = 4.0;
pub const SP2: f32 = 8.0;
pub const SP3: f32 = 12.0;
pub const SP4: f32 = 16.0;
pub const SP6: f32 = 24.0;
pub const SP8: f32 = 32.0;

// ---- 圆角阶梯：行 6 / 卡 12 / 窗 16 ----
pub const R_ROW: f32 = 6.0;
pub const R_CARD: f32 = 12.0;
pub const R_WINDOW: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeMode {
    Dark,
    Light,
}

#[derive(Clone, Copy)]
pub struct Tokens {
    pub canvas: Color32,
    pub shell: Color32,
    pub panel: Color32,
    pub panel_elevated: Color32,
    pub field: Color32,
    pub border: Color32,
    pub border_soft: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_dim: Color32,
    pub danger_soft: Color32,
    pub success_soft: Color32,
    pub warn_soft: Color32,
    pub info_soft: Color32,
}

/// Pure palette selection (testable).
pub fn tokens_for(mode: ChromeMode) -> Tokens {
    match mode {
        ChromeMode::Dark => Tokens {
            canvas: Color32::from_rgb(0x0C, 0x0B, 0x0A),
            shell: Color32::from_rgb(0x14, 0x13, 0x12),
            panel: Color32::from_rgb(0x1E, 0x1D, 0x1C),
            panel_elevated: Color32::from_rgb(0x28, 0x27, 0x26),
            field: Color32::from_rgb(0x24, 0x27, 0x2C),
            border: Color32::from_rgb(0x3A, 0x38, 0x36),
            border_soft: Color32::from_rgb(0x2A, 0x28, 0x26),
            text: Color32::from_rgb(0xF5, 0xF5, 0xF7),
            text_muted: Color32::from_rgb(0x86, 0x86, 0x8B),
            text_dim: Color32::from_rgb(0x5C, 0x5C, 0x60),
            danger_soft: Color32::from_rgb(0x3A, 0x22, 0x18),
            success_soft: Color32::from_rgb(0x14, 0x33, 0x26),
            warn_soft: Color32::from_rgb(0x3A, 0x2E, 0x14),
            info_soft: Color32::from_rgb(0x1C, 0x2A, 0x3A),
        },
        ChromeMode::Light => Tokens {
            canvas: Color32::from_rgb(0xF5, 0xF5, 0xF7),
            shell: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            panel: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            panel_elevated: Color32::from_rgb(0xE4, 0xE2, 0xE1),
            field: Color32::from_rgb(0xE8, 0xE8, 0xED),
            border: Color32::from_rgb(0xBF, 0xB7, 0xB3),
            border_soft: Color32::from_rgb(0xD0, 0xCB, 0xC7),
            text: Color32::from_rgb(0x1D, 0x1D, 0x1F),
            text_muted: Color32::from_rgb(0x6E, 0x6E, 0x73),
            text_dim: Color32::from_rgb(0x86, 0x86, 0x8B),
            danger_soft: Color32::from_rgb(0xFD, 0xE8, 0xDC),
            success_soft: Color32::from_rgb(0xDC, 0xF7, 0xE8),
            warn_soft: Color32::from_rgb(0xFB, 0xF0, 0xDA),
            info_soft: Color32::from_rgb(0xE0, 0xEC, 0xF8),
        },
    }
}

thread_local! {
    static CHROME: Cell<ChromeMode> = const { Cell::new(ChromeMode::Dark) };
}

pub fn current_chrome() -> ChromeMode {
    CHROME.with(|c| c.get())
}

fn t() -> Tokens {
    tokens_for(current_chrome())
}

// Compatibility names used across main.rs
pub fn canvas() -> Color32 { t().canvas }
pub fn shell() -> Color32 { t().shell }
pub fn text() -> Color32 { t().text }
pub fn text_muted() -> Color32 { t().text_muted }

/// Apply whole-window chrome for Dark or Light (true appearance linkage).
pub fn apply_agentos_visuals(ctx: &egui::Context, mode: ChromeMode) {
    CHROME.with(|c| c.set(mode));
    let tok = tokens_for(mode);
    let mut v = if matches!(mode, ChromeMode::Dark) {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.dark_mode = matches!(mode, ChromeMode::Dark);
    v.override_text_color = Some(tok.text);
    v.widgets.noninteractive.bg_fill = tok.panel;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, tok.text_muted);
    v.widgets.inactive.bg_fill = tok.panel_elevated;
    v.widgets.inactive.weak_bg_fill = tok.panel_elevated;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, tok.text);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, tok.border_soft);
    v.widgets.hovered.bg_fill = if v.dark_mode {
        Color32::from_rgb(0x32, 0x30, 0x2E)
    } else {
        Color32::from_rgb(0xEE, 0xEC, 0xEA)
    };
    v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, tok.border);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, tok.text);
    v.widgets.active.bg_fill = tok.panel_elevated;
    v.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.open.bg_fill = tok.panel_elevated;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 40);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.window_fill = tok.canvas;
    v.panel_fill = tok.shell;
    v.extreme_bg_color = tok.canvas;
    v.faint_bg_color = tok.panel;
    v.code_bg_color = tok.field;
    v.window_stroke = Stroke::new(1.0, tok.border_soft);
    v.window_rounding = Rounding::same(14.0);
    v.menu_rounding = Rounding::same(10.0);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = DANGER;
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 8.0);
    style.spacing.indent = 16.0;
    style.interaction.selectable_labels = false;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(22.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(14.5, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(14.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::new(12.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::new(13.0, egui::FontFamily::Monospace),
    );
    ctx.set_style(style);
}

// Fixed dark-only color constants were removed: they broke light chrome (white-on-light).
// Always use tokens_for / text() / text_muted() / canvas() / shell().

pub fn card_frame() -> Frame {
    let tok = t();
    Frame::none()
        .fill(tok.panel)
        .stroke(Stroke::new(1.0, tok.border_soft))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(18.0, 16.0))
}

pub fn card_elevated() -> Frame {
    let tok = t();
    Frame::none()
        .fill(tok.panel_elevated)
        .stroke(Stroke::new(1.0, tok.border))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
}

pub fn danger_frame() -> Frame {
    let tok = t();
    Frame::none()
        .fill(tok.danger_soft)
        .stroke(Stroke::new(1.0, Color32::from_rgb(0x6A, 0x3A, 0x28)))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
}

pub fn title_text(s: impl Into<String>) -> RichText {
    RichText::new(s).color(t().text).size(22.0).strong()
}
pub fn section_title(s: impl Into<String>) -> RichText {
    RichText::new(s).color(t().text).size(15.0).strong()
}
pub fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).color(t().text_muted).size(13.0)
}
pub fn dim(s: impl Into<String>) -> RichText {
    RichText::new(s).color(t().text_dim).size(12.0)
}

pub fn kv_row(ui: &mut Ui, key: &str, value: impl AsRef<str>) {
    let tok = t();
    ui.horizontal(|ui| {
        ui.set_min_width(ui.available_width());
        ui.label(muted(key));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value.as_ref()).color(tok.text).size(14.0));
        });
    });
}

pub fn status_pill(ui: &mut Ui, text: &str, ok: bool) {
    let (bg, fg) = if ok {
        (Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 28), ACCENT)
    } else {
        (Color32::from_rgba_unmultiplied(0xEF, 0x6F, 0x2E, 36), WARN)
    };
    Frame::none()
        .fill(bg)
        .rounding(Rounding::same(20.0))
        .inner_margin(Margin::symmetric(10.0, 4.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).size(12.0).strong());
        });
}

pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let pad = Vec2::new(18.0, 9.0);
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_owned(),
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
            ACCENT_ON,
        )
    });
    let desired = galley.size() + pad * 2.0;
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if enabled {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let mut fill = ACCENT;
        if !enabled {
            fill = Color32::from_rgb(0x3A, 0x5A, 0x4A);
        } else if resp.hovered() {
            fill = Color32::from_rgb(0x55, 0xF7, 0xA8);
        }
        if resp.is_pointer_button_down_on() && enabled {
            fill = Color32::from_rgb(0x2C, 0xD8, 0x84);
        }
        ui.painter().rect_filled(rect, Rounding::same(10.0), fill);
        let color = if enabled { ACCENT_ON } else { t().text_dim };
        let g = ui.fonts(|f| {
            f.layout_no_wrap(
                label.to_owned(),
                egui::FontId::new(14.0, egui::FontFamily::Proportional),
                color,
            )
        });
        let text_pos = egui::pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        );
        ui.painter().galley(text_pos, g, color);
    }
    if !enabled {
        resp.clicked = false;
    }
    resp
}

pub fn secondary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let tok = t();
    let pad = Vec2::new(16.0, 8.0);
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_owned(),
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
            tok.text,
        )
    });
    let desired = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            tok.panel_elevated
        } else {
            Color32::TRANSPARENT
        };
        let stroke = Stroke::new(1.0, if resp.hovered() { tok.border } else { tok.border_soft });
        ui.painter()
            .rect(rect, Rounding::same(10.0), fill, stroke);
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(text_pos, galley, tok.text);
    }
    resp
}

pub fn nav_item(ui: &mut Ui, icon: crate::ui_icons::Icon, label: &str, selected: bool) -> egui::Response {
    let tok = t();
    let h = 40.0;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 22)
        } else if resp.hovered() {
            tok.panel_elevated
        } else {
            Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, Rounding::same(10.0), fill);
        if selected {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 2.0, rect.top() + 8.0),
                Vec2::new(3.0, h - 16.0),
            );
            ui.painter()
                .rect_filled(bar, Rounding::same(2.0), ACCENT);
        }
        let icon_color = if selected { ACCENT } else { tok.text_muted };
        let label_color = if selected { tok.text } else { tok.text_muted };
        // 自绘矢量图标（18px，垂直居中于 40px 行高）
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0 + 9.0, rect.center().y),
            Vec2::splat(18.0),
        );
        crate::ui_icons::paint_at(ui.painter(), icon_rect, icon, icon_color);
        ui.painter().text(
            egui::pos2(rect.left() + 44.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
            label_color,
        );
    }
    resp
}

pub fn brand_mark(ui: &mut Ui, subtitle: &str) {
    let tok = t();
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, Rounding::same(10.0), tok.field);
        ui.painter()
            .rect_stroke(rect, Rounding::same(10.0), Stroke::new(1.0, tok.border));
        let c = rect.center();
        ui.painter()
            .circle_stroke(c, 7.0, Stroke::new(2.0, ACCENT));
        ui.painter()
            .circle_filled(egui::pos2(c.x + 2.0, c.y - 1.5), 2.2, ACCENT);
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new("AgentOS X")
                    .color(tok.text)
                    .size(15.0)
                    .strong(),
            );
            ui.label(RichText::new(subtitle).color(tok.text_muted).size(12.0));
        });
    });
}

pub fn accent_progress(ui: &mut Ui, progress: f32) {
    let tok = t();
    let p = progress.clamp(0.0, 1.0);
    let w = ui.available_width().min(420.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 8.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(4.0), tok.panel_elevated);
    if p > 0.0 {
        let mut fill = rect;
        fill.set_width(rect.width() * p);
        ui.painter()
            .rect_filled(fill, Rounding::same(4.0), ACCENT);
    }
}

pub fn group_label(ui: &mut Ui, text: &str) {
    // Mature OS sidebar section label (Win11/macOS-like hierarchy).
    ui.add_space(10.0);
    ui.label(
        RichText::new(text)
            .color(t().text_dim)
            .size(11.0)
            .strong(),
    );
    ui.add_space(6.0);
}

pub fn setting_row(ui: &mut Ui, title: &str, helper: &str, trailing: impl FnOnce(&mut Ui)) {
    let tok = t();
    Frame::none()
        .fill(tok.panel_elevated)
        .stroke(Stroke::new(1.0, tok.border_soft))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 140.0).max(160.0));
                    ui.label(RichText::new(title).color(tok.text).size(14.0).strong());
                    if !helper.is_empty() {
                        ui.add_space(2.0);
                        ui.label(RichText::new(helper).color(tok.text_muted).size(12.0));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    trailing(ui);
                });
            });
        });
}

pub fn related_chip(ui: &mut Ui, label: &str) -> egui::Response {
    secondary_button(ui, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_accent_is_mint() {
        assert_eq!(ACCENT, Color32::from_rgb(0x3D, 0xF5, 0x9A));
    }

    #[test]
    fn light_tokens_not_dark_canvas() {
        let d = tokens_for(ChromeMode::Dark);
        let l = tokens_for(ChromeMode::Light);
        assert_ne!(d.canvas, l.canvas);
        // light canvas is bright
        assert!(l.canvas.r() > 200);
        assert!(d.canvas.r() < 40);
        assert!(matches!(ChromeMode::Light, ChromeMode::Light));
        assert!(!matches!(ChromeMode::Dark, ChromeMode::Light));
    }

    #[test]
    fn adaptive_text_readable_on_light_chrome() {
        let d = tokens_for(ChromeMode::Dark);
        let l = tokens_for(ChromeMode::Light);
        // body text must flip with chrome (never reuse dark #F5F5F7 on light canvas)
        assert_ne!(d.text, l.text);
        assert!(l.text.r() < 80, "light body text must be dark");
        assert!(d.text.r() > 200, "dark body text must be light");
        // light text must contrast with light canvas (not equal RGB)
        assert_ne!(l.text, l.canvas);
    }
}
