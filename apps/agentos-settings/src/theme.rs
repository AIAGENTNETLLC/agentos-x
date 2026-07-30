//! AgentOS X Settings visual system (brand-aligned).
//! Color tokens: brand/COLOR_SYSTEM.md — accent `#3DF59A`, canvas `#0C0B0A`.

use eframe::egui::{self, Color32, Frame, Margin, RichText, Rounding, Sense, Stroke, Ui, Vec2};

// Brand tokens (sRGB)
pub const ACCENT: Color32 = Color32::from_rgb(0x3D, 0xF5, 0x9A);
pub const ACCENT_ON: Color32 = Color32::from_rgb(0x1D, 0x1D, 0x1F);
pub const CANVAS: Color32 = Color32::from_rgb(0x0C, 0x0B, 0x0A);
pub const SHELL: Color32 = Color32::from_rgb(0x14, 0x13, 0x12);
pub const PANEL: Color32 = Color32::from_rgb(0x1E, 0x1D, 0x1C);
pub const PANEL_ELEVATED: Color32 = Color32::from_rgb(0x28, 0x27, 0x26);
pub const FIELD: Color32 = Color32::from_rgb(0x24, 0x27, 0x2C);
pub const BORDER: Color32 = Color32::from_rgb(0x3A, 0x38, 0x36);
pub const BORDER_SOFT: Color32 = Color32::from_rgb(0x2A, 0x28, 0x26);
pub const TEXT: Color32 = Color32::from_rgb(0xF5, 0xF5, 0xF7);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x86, 0x86, 0x8B);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x5C, 0x5C, 0x60);
pub const DANGER: Color32 = Color32::from_rgb(0xEF, 0x6F, 0x2E);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(0x3A, 0x22, 0x18);
pub const WARN: Color32 = Color32::from_rgb(0xEF, 0x6F, 0x2E);

pub const SIDEBAR_W: f32 = 248.0;

/// Apply AgentOS dark product chrome to the egui context.
pub fn apply_agentos_visuals(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = Some(TEXT);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_MUTED);
    v.widgets.inactive.bg_fill = PANEL_ELEVATED;
    v.widgets.inactive.weak_bg_fill = PANEL_ELEVATED;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SOFT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x32, 0x30, 0x2E);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x32, 0x30, 0x2E);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x4A, 0x48, 0x46));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.active.bg_fill = Color32::from_rgb(0x3A, 0x38, 0x36);
    v.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.open.bg_fill = PANEL_ELEVATED;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 40);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.window_fill = CANVAS;
    v.panel_fill = SHELL;
    v.extreme_bg_color = CANVAS;
    v.faint_bg_color = PANEL;
    v.code_bg_color = FIELD;
    v.window_stroke = Stroke::new(1.0, BORDER_SOFT);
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

pub fn card_frame() -> Frame {
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER_SOFT))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(18.0, 16.0))
}

pub fn card_elevated() -> Frame {
    Frame::none()
        .fill(PANEL_ELEVATED)
        .stroke(Stroke::new(1.0, BORDER))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
}

pub fn danger_frame() -> Frame {
    Frame::none()
        .fill(DANGER_SOFT)
        .stroke(Stroke::new(1.0, Color32::from_rgb(0x6A, 0x3A, 0x28)))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
}

pub fn title_text(s: impl Into<String>) -> RichText {
    RichText::new(s).color(TEXT).size(22.0).strong()
}

pub fn section_title(s: impl Into<String>) -> RichText {
    RichText::new(s).color(TEXT).size(15.0).strong()
}

pub fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).color(TEXT_MUTED).size(13.0)
}

pub fn dim(s: impl Into<String>) -> RichText {
    RichText::new(s).color(TEXT_DIM).size(12.0)
}

pub fn kv_row(ui: &mut Ui, key: &str, value: impl AsRef<str>) {
    ui.horizontal(|ui| {
        ui.set_min_width(ui.available_width());
        ui.label(muted(key));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value.as_ref()).color(TEXT).size(14.0));
        });
    });
}

pub fn status_pill(ui: &mut Ui, text: &str, ok: bool) {
    let (bg, fg) = if ok {
        (
            Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 28),
            ACCENT,
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(0xEF, 0x6F, 0x2E, 36),
            WARN,
        )
    };
    Frame::none()
        .fill(bg)
        .rounding(Rounding::same(20.0))
        .inner_margin(Margin::symmetric(10.0, 4.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).size(12.0).strong());
        });
}

/// Primary brand CTA button.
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
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        let color = if enabled { ACCENT_ON } else { TEXT_DIM };
        let g = ui.fonts(|f| {
            f.layout_no_wrap(
                label.to_owned(),
                egui::FontId::new(14.0, egui::FontFamily::Proportional),
                color,
            )
        });
        ui.painter().galley(text_pos, g, color);
    }
    if enabled {
        resp
    } else {
        // swallow clicks when disabled
        resp.clicked = false;
        resp
    }
}

/// Secondary / ghost button.
pub fn secondary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let pad = Vec2::new(16.0, 8.0);
    let galley = ui.fonts(|f| {
        f.layout_no_wrap(
            label.to_owned(),
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
            TEXT,
        )
    });
    let desired = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            PANEL_ELEVATED
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if resp.hovered() {
            Stroke::new(1.0, Color32::from_rgb(0x55, 0x53, 0x50))
        } else {
            Stroke::new(1.0, BORDER)
        };
        ui.painter()
            .rect(rect, Rounding::same(10.0), fill, stroke);
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(text_pos, galley, TEXT);
    }
    resp
}

/// Sidebar nav row with icon glyph + label.
pub fn nav_item(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> egui::Response {
    let h = 40.0;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 22)
        } else if resp.hovered() {
            Color32::from_rgb(0x1C, 0x1B, 0x1A)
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
        let icon_color = if selected { ACCENT } else { TEXT_MUTED };
        let label_color = if selected { TEXT } else { TEXT_MUTED };
        ui.painter().text(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            icon,
            egui::FontId::new(15.0, egui::FontFamily::Proportional),
            icon_color,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 40.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
            label_color,
        );
    }
    resp
}

pub fn brand_mark(ui: &mut Ui) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, Rounding::same(10.0), FIELD);
        ui.painter().rect_stroke(
            rect,
            Rounding::same(10.0),
            Stroke::new(1.0, BORDER),
        );
        let c = rect.center();
        let r = 7.0;
        ui.painter()
            .circle_filled(c, r + 1.0, Color32::from_rgb(0x2A, 0x2D, 0x32));
        ui.painter().circle_stroke(c, r, Stroke::new(2.0, ACCENT));
        ui.painter()
            .circle_filled(egui::pos2(c.x + 2.0, c.y - 1.5), 2.2, ACCENT);

        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new("AgentOS X")
                    .color(TEXT)
                    .size(15.0)
                    .strong(),
            );
            ui.label(RichText::new("系统设置").color(TEXT_MUTED).size(12.0));
        });
    });
}

pub fn accent_progress(ui: &mut Ui, progress: f32) {
    let p = progress.clamp(0.0, 1.0);
    let h = 8.0;
    let w = ui.available_width().min(420.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    ui.painter().rect_filled(
        rect,
        Rounding::same(4.0),
        Color32::from_rgb(0x2A, 0x28, 0x26),
    );
    if p > 0.0 {
        let mut fill = rect;
        fill.set_width(rect.width() * p);
        ui.painter()
            .rect_filled(fill, Rounding::same(4.0), ACCENT);
    }
}

pub fn group_label(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(text)
            .color(TEXT_DIM)
            .size(11.0)
            .strong(),
    );
    ui.add_space(4.0);
}

/// macOS/GNOME/Win style setting row: title + helper left, trailing control right.
pub fn setting_row(
    ui: &mut Ui,
    title: &str,
    helper: &str,
    trailing: impl FnOnce(&mut Ui),
) {
    Frame::none()
        .fill(PANEL_ELEVATED)
        .stroke(Stroke::new(1.0, BORDER_SOFT))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 140.0).max(160.0));
                    ui.label(RichText::new(title).color(TEXT).size(14.0).strong());
                    if !helper.is_empty() {
                        ui.add_space(2.0);
                        ui.label(RichText::new(helper).color(TEXT_MUTED).size(12.0));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    trailing(ui);
                });
            });
        });
}

/// Related-settings chip (deep link).
pub fn related_chip(ui: &mut Ui, label: &str) -> egui::Response {
    secondary_button(ui, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_accent_is_mint() {
        assert_eq!(ACCENT, Color32::from_rgb(0x3D, 0xF5, 0x9A));
        assert_eq!(CANVAS, Color32::from_rgb(0x0C, 0x0B, 0x0A));
    }
}
