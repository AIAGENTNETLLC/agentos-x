//! AgentOS 设计语言 v1 · 组件库（本仓自研，零第三方组件依赖 — kent 铁律 2026-08-03）
//!
//! 规范：44px 行高 / 发丝分隔 / 行尾控件 / 行首 20px 图标位；
//! Switch 80ms 位移（ctx.animate_bool）；禁用一切抖动。

use eframe::egui::{self, Align, Color32, CursorIcon, Layout, Response, RichText, Sense, Stroke, Ui, Vec2};

use crate::theme;
use crate::ui_icons::{self, Icon};

fn tok() -> theme::Tokens {
    theme::tokens_for(theme::current_chrome())
}

// ---------------------------------------------------------------- Switch

/// 真开关：36×22 轨道 + 18px 滑块，80ms 位移（egui animate_bool，动画时长跟随 style.animation_time）。
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let size = Vec2::new(36.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(resp.id, *on);
        let t = t * t * (3.0 - 2.0 * t); // smoothstep，起步/落点无速度突变
        let tk = tok();
        // egui 0.29 无 Color32::blend（0.30+ API）→ 手写 RGB 插值
        let lerp8 = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
        let off = tk.panel_elevated;
        let track = Color32::from_rgb(
            lerp8(off.r(), theme::ACCENT.r()),
            lerp8(off.g(), theme::ACCENT.g()),
            lerp8(off.b(), theme::ACCENT.b()),
        );
        let radius = rect.height() / 2.0;
        ui.painter().rect_filled(rect, radius, track);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, tk.border));
        let knob_r = 8.0;
        let x = egui::lerp(rect.left() + 3.0 + knob_r..=rect.right() - 3.0 - knob_r, t);
        let cy = rect.center().y;
        // 滑块：浅色主题用白、深色用近白，开关关闭时略暗
        let knob = Color32::from_rgb(0xF5, 0xF5, 0xF7);
        ui.painter().circle_filled(egui::pos2(x, cy), knob_r, knob);
        ui.painter()
            .circle_stroke(egui::pos2(x, cy), knob_r, Stroke::new(1.0, tk.border_soft));
    }
    resp
}

// ---------------------------------------------------------------- Segmented

/// 分段器（电源模式/缩放档位/12-24h）：等分槽 + 选中滑块。
pub fn segmented(ui: &mut Ui, options: &[&str], selected: &mut usize) -> Response {
    let tk = tok();
    let h = 30.0;
    let w = ui.available_width().min(360.0);
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, 8.0, tk.panel_elevated);
        let n = options.len().max(1) as f32;
        let slot_w = rect.width() / n;
        let sel = (*selected).min(options.len().saturating_sub(1));
        let pill = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 2.0 + slot_w * sel as f32, rect.top() + 2.0),
            Vec2::new(slot_w - 4.0, h - 4.0),
        );
        ui.painter().rect_filled(pill, 7.0, tk.panel);
        ui.painter().rect_stroke(pill, 7.0, Stroke::new(1.0, tk.border));
        for (i, opt) in options.iter().enumerate() {
            let cx = rect.left() + slot_w * (i as f32 + 0.5);
            let slot_rect = egui::Rect::from_center_size(
                egui::pos2(cx, rect.center().y),
                Vec2::new(slot_w, h),
            );
            let color = if i == sel { tk.text } else { tk.text_muted };
            ui.painter().text(
                slot_rect.center(),
                egui::Align2::CENTER_CENTER,
                *opt,
                egui::FontId::proportional(13.0),
                color,
            );
            let hit = ui.interact(slot_rect, resp.id.with(i), Sense::click());
            if hit.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if hit.clicked() {
                *selected = i;
                resp.mark_changed();
            }
        }
    }
    resp
}

// ---------------------------------------------------------------- SectionCard

/// 分组卡：可选卡标题 + 圆角 12 卡体（主题 card_frame 同语言）。
pub fn section_card(ui: &mut Ui, title: Option<&str>, add: impl FnOnce(&mut Ui)) {
    if let Some(t) = title {
        ui.label(theme::section_title(t));
        ui.add_space(6.0);
    }
    theme::card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui);
    });
}

// ---------------------------------------------------------------- ListRow

/// 列表行：20px 图标位 + 标题/副题 + 行尾控件。返回行 Response。
/// 发丝分隔由 `hairline` 在行间显式调用（末行不画）。
pub fn list_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    add_end: impl FnOnce(&mut Ui),
) -> Response {
    let tk = tok();
    let h = if subtitle.is_some() { 52.0 } else { 44.0 };
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        let mut text_x = rect.left() + 2.0;
        if let Some(ic) = icon {
            let r = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 2.0 + 10.0, rect.center().y),
                Vec2::splat(20.0),
            );
            ui_icons::paint_at(ui.painter(), r, ic, tk.text_muted);
            text_x += 28.0;
        }
        let title_y = if subtitle.is_some() {
            rect.center().y - 10.0
        } else {
            rect.center().y
        };
        ui.painter().text(
            egui::pos2(text_x, title_y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(14.0),
            tk.text,
        );
        if let Some(sub) = subtitle {
            ui.painter().text(
                egui::pos2(text_x, rect.center().y + 12.0),
                egui::Align2::LEFT_CENTER,
                sub,
                egui::FontId::proportional(12.0),
                tk.text_muted,
            );
        }
    }
    // 行尾控件：在已分配行内右对齐覆盖（allocate_ui_at_rect 不推布局）
    let end_w = (rect.width() * 0.45).min(320.0);
    let end_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - end_w, rect.top()),
        rect.max,
    );
    let mut end_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(end_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    add_end(&mut end_ui);
    resp
}

/// 发丝分隔线（1px，border_soft，左右缩进对齐文字起点）。
pub fn hairline(ui: &mut Ui) {
    let tk = tok();
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().hline(rect.left() + 30.0..=rect.right(), rect.top(), Stroke::new(1.0, tk.border_soft));
    }
}

// ---------------------------------------------------------------- PageHeader

/// 页头：20px 标题 + 副题 + 右侧动作区（无动作传空闭包）。
pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str, add_actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).color(tok().text).size(20.0).strong());
            ui.label(theme::muted(subtitle));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            add_actions(ui);
        });
    });
}

// ---------------------------------------------------------------- ComboRow

/// 下拉行（分辨率/时区/音频设备）：ListRow 壳 + 行尾 ComboBox。
/// `items` 为人性化显示名；`selected` 为索引；返回是否变更。
pub fn combo_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    title: &str,
    subtitle: Option<&str>,
    items: &[String],
    selected: &mut usize,
) -> bool {
    let mut changed = false;
    let cur = items.get(*selected).cloned().unwrap_or_default();
    list_row(ui, icon, title, subtitle, |ui| {
        egui::ComboBox::from_id_salt((title, ui.id()))
            .selected_text(RichText::new(&cur).size(13.0))
            .width(220.0)
            .show_ui(ui, |ui| {
                for (i, it) in items.iter().enumerate() {
                    if ui.selectable_label(i == *selected, it).clicked() {
                        *selected = i;
                        changed = true;
                    }
                }
            });
    });
    changed
}

// ---------------------------------------------------------------- SliderRow

/// 滑块行（音量/指针速度）：图标 + 标题 + 行尾滑块与实时值。
pub fn slider_row(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    format: impl Fn(f32) -> String,
) -> Response {
    list_row(ui, Some(icon), title, None, |ui| {
        let val_text = format(*value);
        ui.label(RichText::new(val_text).color(tok().text_muted).size(12.0));
        let s = ui.add(egui::Slider::new(value, range).show_value(false).trailing_fill(true));
        if s.changed() {
            // changed 冒泡由调用方 resp 读取
        }
    })
}

// ---------------------------------------------------------------- SearchField

/// 侧栏搜索框：放大镜图标 + TextEdit（替代裸 TextEdit 的组件化）。
pub fn search_field(ui: &mut Ui, query: &mut String, hint: &str) -> Response {
    let tk = tok();
    let h = 32.0;
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, 8.0, tk.field);
        ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, tk.border_soft));
        let ir = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 18.0, rect.center().y),
            Vec2::splat(14.0),
        );
        ui_icons::paint_at(ui.painter(), ir, Icon::Search, tk.text_dim);
    }
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 32.0, rect.top() + 2.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 2.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.add(
        egui::TextEdit::singleline(query)
            .desired_width(f32::INFINITY)
            .hint_text(hint)
            .frame(false),
    )
}

// ---------------------------------------------------------------- EmptyState

/// 空态：居中大图标 + 标题 + 引导文案 + 可选主按钮。返回主按钮 Response（无按钮时为行 Response）。
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, body: &str, action: Option<&str>) -> Option<Response> {
    let tk = tok();
    let mut clicked = None;
    ui.vertical_centered(|ui| {
        ui.add_space(36.0);
        ui_icons::paint(ui, icon, 48.0, tk.text_dim);
        ui.add_space(10.0);
        ui.label(RichText::new(title).color(tk.text).size(15.0).strong());
        ui.add_space(4.0);
        ui.label(RichText::new(body).color(tk.text_muted).size(13.0));
        if let Some(label) = action {
            ui.add_space(14.0);
            clicked = Some(theme::primary_button(ui, label, true));
        }
        ui.add_space(28.0);
    });
    clicked
}

// ---------------------------------------------------------------- DeviceGlyph

/// 总览页设备图：自绘桌面机大 glyph（显示器 + 底座 + 品牌点）。
pub fn device_glyph(ui: &mut Ui, size: f32) {
    let tk = tok();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let s = size / 96.0; // 96 网格
    let o = rect.min;
    let pt = |x: f32, y: f32| egui::pos2(o.x + x * s, o.y + y * s);
    // 屏幕
    let screen = egui::Rect::from_min_max(pt(8.0, 10.0), pt(88.0, 62.0));
    p.rect_filled(screen, 6.0 * s, tk.panel_elevated);
    p.rect_stroke(screen, 6.0 * s, Stroke::new((1.5 * s).max(1.0), tk.border));
    // 屏内品牌光晕点
    p.circle_filled(screen.center(), 6.0 * s, theme::ACCENT.gamma_multiply(0.85));
    // 支架 + 底座
    p.line_segment([pt(48.0, 62.0), pt(48.0, 76.0)], Stroke::new((2.5 * s).max(1.0), tk.border));
    p.line_segment([pt(32.0, 80.0), pt(64.0, 80.0)], Stroke::new((3.0 * s).max(1.2), tk.border));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 组件函数签名可构造（布局行为由宇真机截图验收）。
    #[test]
    fn api_surface_compiles() {
        let _ = switch as fn(&mut Ui, &mut bool) -> Response;
        let _ = segmented as fn(&mut Ui, &[&str], &mut usize) -> Response;
        let _ = hairline as fn(&mut Ui);
        let _ = search_field as fn(&mut Ui, &mut String, &str) -> Response;
        let _ = device_glyph as fn(&mut Ui, f32);
    }
}
