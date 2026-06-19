//! 系统健康一屏 UI 场景构建（vello 场景·Linux-only）
//!
//! OS 内置「系统健康」面板：Mac 系统级质感（kent 钉死的唯一对标）。
//! 数据模型在 dashboard.rs（跨平台），本文件只把 DashboardState 画成 vello Scene
//! + 提供 layout/hit-test（学 conversation_ui「画在哪 = 点在哪」纪律：draw 与
//! hit-test 共用 dashboard_layout() 同一套坐标）。
//!
//! 一屏布局（自上而下·单列卡片堆叠，留白克制）：
//!   顶栏（0..56）         — 标题「系统健康」+ 右侧【← 返回对话】按钮
//!   内容区（56..h）       — 系统资源卡（CPU/内存/磁盘进度条 + 运行时长）
//!                           agent 状态卡（守护进程/身份/最近推理）
//!                           最近动作卡（最近 N 条列表·空态「暂无记录」）

use vello::{
    kurbo::{Affine, Circle, Rect, RoundedRect},
    peniko::{Color, Fill},
    Scene,
};

use super::dashboard::{format_bytes, format_uptime, DashboardFocus, DashboardState, SystemVitals};
use super::firstboot_ui::{draw_focus_ring, HitRect};
use super::style;
use super::i18n::{t, Locale, MsgKey};
use super::text::{FontWeight, HAlign, TextRenderer, TEXT_MUTED, TEXT_PRIMARY};

// ─── Mac 调色板（与 conversation_ui 同色系·注释写真实值）────────────────────

/// 全屏画布底色·Mac 浅灰 rgb(242,242,247)
const BG_CANVAS: Color = Color::from_rgba8(242, 242, 247, 255);
/// 栏底/卡片白 rgb(255,255,255)
const BAR_WHITE: Color = Color::from_rgba8(255, 255, 255, 255);
/// 分割线灰 rgb(229,229,234)
const DIVIDER_GRAY: Color = Color::from_rgba8(229, 229, 234, 255);
/// 进度槽底灰 rgb(229,229,234)
const TRACK_GRAY: Color = Color::from_rgba8(229, 229, 234, 255);
/// 中性按钮灰底 rgb(229,229,234)（返回按钮）
const NEUTRAL_BTN: Color = Color::from_rgba8(229, 229, 234, 255);
/// 中性按钮灰底·hover 加深 rgb(214,214,219)
const NEUTRAL_BTN_HOVER: Color = Color::from_rgba8(214, 214, 219, 255);
/// 系统蓝 rgb(0,122,255)（健康进度条 < 70%）
const GAUGE_BLUE: Color = Color::from_rgba8(0, 122, 255, 255);
/// 系统橙 rgb(255,149,0)（进度条 70..90% 警示）
const GAUGE_WARN: Color = Color::from_rgba8(255, 149, 0, 255);
/// 系统红 rgb(255,59,48)（进度条 ≥90% 危险）
const GAUGE_DANGER: Color = Color::from_rgba8(255, 59, 48, 255);
/// 系统绿 rgb(52,199,89)（守护进程在线点）
const ACCENT_GREEN: Color = Color::from_rgba8(52, 199, 89, 255);
/// 离线灰 rgb(174,174,178)（守护进程停止点）
const OFFLINE_GRAY: Color = Color::from_rgba8(174, 174, 178, 255);

// ─── 布局常量（像素·写死对标 Mac）─────────────────────────────────────────

const TOPBAR_H: f64 = 56.0;
const EDGE_MARGIN: f64 = 24.0;
/// 卡片间距 / 卡片内边距。
const CARD_GAP: f64 = 16.0;
const CARD_PAD: f64 = 18.0;
/// 卡片圆角。
const CARD_RADIUS: f64 = 14.0;
/// 返回按钮宽 / 高 / 圆角。
const BACK_BTN_W: f64 = 128.0;
const BACK_BTN_H: f64 = 34.0;
const BACK_BTN_RADIUS: f64 = 9.0;
/// 进度条槽高 / 圆角。
const GAUGE_H: f64 = 8.0;
const GAUGE_RADIUS: f64 = 4.0;
/// 资源卡每行（标签 + 进度条 + 数值）行高。
const VITAL_ROW_H: f64 = 40.0;
/// 最近动作列表每行高。
const ACTION_ROW_H: f64 = 30.0;
/// 最近动作最多展示条数（超出截断·避免溢出一屏）。
const MAX_ACTIONS: usize = 6;

// ─── 布局结构体（draw 和 hit-test 唯一坐标来源）─────────────────────────────

/// 系统健康一屏布局（顶栏 + 返回按钮·内容卡片由绘制内部按序流式排布）。
pub struct DashboardLayout {
    pub topbar: HitRect,
    /// 【← 返回对话】按钮（顶栏右侧·垂直居中）。
    pub back_button: HitRect,
}

/// 可命中的交互元素。
#[derive(Debug, Clone, PartialEq)]
pub enum DashboardHitElement {
    /// 返回对话按钮。
    BackButton,
}

impl DashboardLayout {
    pub fn hit_test(&self, px: f64, py: f64) -> Option<DashboardHitElement> {
        if self.back_button.contains(px, py) {
            return Some(DashboardHitElement::BackButton);
        }
        None
    }
}

/// 计算当前帧布局（draw 与 hit-test 唯一坐标来源·只含交互元素：顶栏 + 返回按钮）。
pub fn dashboard_layout(width: u32, height: u32) -> DashboardLayout {
    let w = width as f64;
    let topbar = HitRect::new(0.0, 0.0, w, TOPBAR_H);

    let btn_y0 = (TOPBAR_H - BACK_BTN_H) / 2.0;
    let btn_x1 = w - EDGE_MARGIN;
    let btn_x0 = btn_x1 - BACK_BTN_W;
    let back_button = HitRect::new(btn_x0, btn_y0, btn_x1, btn_y0 + BACK_BTN_H);

    DashboardLayout { topbar, back_button }
}

// ─── 公共入口 ─────────────────────────────────────────────────────────────

/// 根据 `DashboardState` 构建 vello 系统健康一屏场景（每帧完整重建·无增量）。
pub fn build_dashboard_scene(
    state: &DashboardState,
    width: u32,
    height: u32,
    text: &mut TextRenderer,
    hovered: Option<&DashboardHitElement>,
) -> Scene {
    let mut scene = Scene::new();
    let layout = dashboard_layout(width, height);
    let w = width as f64;
    let h = height as f64;

    // 1. 全屏浅灰画布
    scene.fill(Fill::NonZero, Affine::IDENTITY, BG_CANVAS, None, &Rect::new(0.0, 0.0, w, h));

    // 2. 内容卡片区（顶栏下方·单列流式排布·从 content_x0 到 content_x1）
    let content_x0 = EDGE_MARGIN;
    let content_x1 = w - EDGE_MARGIN;
    let mut y = TOPBAR_H + CARD_GAP;

    // 卡 1：系统资源（CPU/内存/磁盘 + 运行时长）
    y = draw_vitals_card(&mut scene, &state.vitals, state.locale, content_x0, content_x1, y, text);
    y += CARD_GAP;

    // 卡 2：agent 状态
    y = draw_agent_card(&mut scene, state, content_x0, content_x1, y, text);
    y += CARD_GAP;

    // 卡 3：最近动作（剩余高度·受一屏限制截断）
    draw_actions_card(&mut scene, state, content_x0, content_x1, y, h, text);

    // 3. 顶栏（最后画·盖住卡片可能的顶部溢出）
    draw_topbar(&mut scene, &layout, state.locale, text, hovered);

    // 4. T6 键盘焦点环（返回按钮·Mac 风蓝色）。
    if let Some(DashboardFocus::BackButton) = state.focus {
        draw_focus_ring(&mut scene, &layout.back_button, BACK_BTN_RADIUS);
    }

    scene
}

// ─── 顶栏 ─────────────────────────────────────────────────────────────────

fn draw_topbar(
    scene: &mut Scene,
    layout: &DashboardLayout,
    locale: Locale,
    text: &mut TextRenderer,
    hovered: Option<&DashboardHitElement>,
) {
    let bar = &layout.topbar;
    // 白底 + 底部 1px 分割线
    scene.fill(Fill::NonZero, Affine::IDENTITY, BAR_WHITE, None, &Rect::new(bar.x0, bar.y0, bar.x1, bar.y1));
    scene.fill(Fill::NonZero, Affine::IDENTITY, DIVIDER_GRAY, None, &Rect::new(bar.x0, bar.y1 - 1.0, bar.x1, bar.y1));

    // 标题（左 24px·17px Semibold 近黑·顶栏内垂直居中）
    text.draw_text_in_box_w(
        scene, t(MsgKey::DashboardTitle, locale),
        EDGE_MARGIN, bar.y0, bar.x1, bar.y1,
        17.0, TEXT_PRIMARY, HAlign::Left(0.0), FontWeight::Semibold,
    );

    // 【← 返回对话】按钮（中性灰底·近黑字·hover 加深）
    let b = &layout.back_button;
    let back_hovered = matches!(hovered, Some(DashboardHitElement::BackButton));
    let btn_color = if back_hovered { NEUTRAL_BTN_HOVER } else { NEUTRAL_BTN };
    scene.fill(
        Fill::NonZero, Affine::IDENTITY, btn_color, None,
        &RoundedRect::new(b.x0, b.y0, b.x1, b.y1, BACK_BTN_RADIUS),
    );
    text.draw_text_in_box_w(
        scene, t(MsgKey::DashboardBack, locale),
        b.x0, b.y0, b.x1, b.y1,
        13.0, TEXT_PRIMARY, HAlign::Center, FontWeight::Semibold,
    );
}

// ─── 卡片外壳（白底 + 灰描边模拟 + 标题）────────────────────────────────────

/// 画卡片底（外框灰 + 内缩 1px 白填充·学 conversation_ui 气泡描边法）+ 卡标题，
/// 返回标题下方内容起始 y。
fn draw_card_shell(
    scene: &mut Scene,
    title: &str,
    x0: f64,
    x1: f64,
    y0: f64,
    height: f64,
    text: &mut TextRenderer,
) -> f64 {
    let y1 = y0 + height;
    // Mac 风内容卡：真高斯软阴影（底卡档·几乎贴地）+ 白底 + 发丝线边框，
    // 替掉旧的「填边框矩形 + 内缩 1px 白卡」伪边框（圆角不齐 + 边偏粗）。
    style::draw_card(scene, &Rect::new(x0, y0, x1, y1), CARD_RADIUS, style::Elevation::Card);
    // 卡标题（13px Semibold 弱文字·小标题观感）
    let title_y = y0 + CARD_PAD;
    text.draw_text_w(scene, title, x0 + CARD_PAD, title_y, 13.0, TEXT_MUTED, FontWeight::Semibold);
    title_y + 24.0
}

// ─── 卡 1：系统资源 ─────────────────────────────────────────────────────────

fn draw_vitals_card(
    scene: &mut Scene,
    vitals: &SystemVitals,
    locale: Locale,
    x0: f64,
    x1: f64,
    y0: f64,
    text: &mut TextRenderer,
) -> f64 {
    // 三个百分比量条行 + 运行时长一行
    let card_h = CARD_PAD + 24.0 + VITAL_ROW_H * 3.0 + 28.0 + CARD_PAD;
    let mut y = draw_card_shell(scene, t(MsgKey::DashboardCardVitals, locale), x0, x1, y0, card_h, text);

    let row_x0 = x0 + CARD_PAD;
    let row_x1 = x1 - CARD_PAD;
    let unknown = t(MsgKey::DashboardValueUnknown, locale);

    // CPU / 内存 / 磁盘三量条
    draw_gauge_row(scene, t(MsgKey::DashboardVitalsCpu, locale), vitals.cpu_percent, None, unknown, row_x0, row_x1, y, text);
    y += VITAL_ROW_H;
    let mem_value = match (vitals.mem_used_bytes, vitals.mem_total_bytes) {
        (Some(u), Some(t)) => Some(format!("{} / {}", format_bytes(u), format_bytes(t))),
        _ => None,
    };
    draw_gauge_row(scene, t(MsgKey::DashboardVitalsMem, locale), vitals.mem_percent(), mem_value, unknown, row_x0, row_x1, y, text);
    y += VITAL_ROW_H;
    let disk_value = match (vitals.disk_used_bytes, vitals.disk_total_bytes) {
        (Some(u), Some(t)) => Some(format!("{} / {}", format_bytes(u), format_bytes(t))),
        _ => None,
    };
    draw_gauge_row(scene, t(MsgKey::DashboardVitalsDisk, locale), vitals.disk_percent(), disk_value, unknown, row_x0, row_x1, y, text);
    y += VITAL_ROW_H;

    // 运行时长（标签左·值右·无量条）
    let uptime_str = vitals.uptime_secs.map(format_uptime).unwrap_or_else(|| unknown.to_string());
    text.draw_text(scene, t(MsgKey::DashboardVitalsUptime, locale), row_x0, y + 2.0, 13.0, TEXT_MUTED);
    let m = text.measure(&uptime_str, 13.0);
    text.draw_text(scene, &uptime_str, row_x1 - m.width, y + 2.0, 13.0, TEXT_PRIMARY);

    y0 + card_h
}

/// 单个资源量条行：标签（左）+ 数值/百分比（右）+ 下方进度条。
/// percent=None → 画空槽 + 右侧「未知」（绝不画半截条）。
#[allow(clippy::too_many_arguments)]
fn draw_gauge_row(
    scene: &mut Scene,
    label: &str,
    percent: Option<f32>,
    value_text: Option<String>,
    unknown: &str,
    x0: f64,
    x1: f64,
    y: f64,
    text: &mut TextRenderer,
) {
    // 标签（左·13px 近黑）
    text.draw_text(scene, label, x0, y, 13.0, TEXT_PRIMARY);

    // 右侧值：优先展示 value_text（如 "2GB / 8GB"），否则展示百分比，再否则「未知」
    let right = match (&value_text, percent) {
        (Some(v), Some(p)) => format!("{}  ({:.0}%)", v, p),
        (Some(v), None) => v.clone(),
        (None, Some(p)) => format!("{:.0}%", p),
        (None, None) => unknown.to_string(),
    };
    let m = text.measure(&right, 12.0);
    text.draw_text(scene, &right, x1 - m.width, y, 12.0, TEXT_MUTED);

    // 进度条（标签下方 22px·全宽槽 + 填充）
    let bar_y0 = y + 22.0;
    scene.fill(
        Fill::NonZero, Affine::IDENTITY, TRACK_GRAY, None,
        &RoundedRect::new(x0, bar_y0, x1, bar_y0 + GAUGE_H, GAUGE_RADIUS),
    );
    if let Some(p) = percent {
        let frac = (p / 100.0).clamp(0.0, 1.0) as f64;
        if frac > 0.0 {
            let fill_x1 = x0 + (x1 - x0) * frac;
            // 颜色按健康度分级：<70 蓝 / 70..90 橙 / ≥90 红
            let color = if p >= 90.0 { GAUGE_DANGER } else if p >= 70.0 { GAUGE_WARN } else { GAUGE_BLUE };
            scene.fill(
                Fill::NonZero, Affine::IDENTITY, color, None,
                &RoundedRect::new(x0, bar_y0, fill_x1.max(x0 + GAUGE_H), bar_y0 + GAUGE_H, GAUGE_RADIUS),
            );
        }
    }
}

// ─── 卡 2：agent 状态 ───────────────────────────────────────────────────────

fn draw_agent_card(
    scene: &mut Scene,
    state: &DashboardState,
    x0: f64,
    x1: f64,
    y0: f64,
    text: &mut TextRenderer,
) -> f64 {
    let locale = state.locale;
    let agent = &state.agent;
    let card_h = CARD_PAD + 24.0 + 28.0 * 3.0 + CARD_PAD;
    let mut y = draw_card_shell(scene, t(MsgKey::DashboardCardAgent, locale), x0, x1, y0, card_h, text);

    let row_x0 = x0 + CARD_PAD;
    let row_x1 = x1 - CARD_PAD;
    let unknown = t(MsgKey::DashboardValueUnknown, locale);

    // 守护进程（标签左·状态点 + 文案右）
    text.draw_text(scene, t(MsgKey::DashboardAgentDaemon, locale), row_x0, y, 13.0, TEXT_MUTED);
    let daemon_text = if agent.daemon_running {
        t(MsgKey::DashboardAgentDaemonRunning, locale)
    } else {
        t(MsgKey::DashboardAgentDaemonStopped, locale)
    };
    let dot_color = if agent.daemon_running { ACCENT_GREEN } else { OFFLINE_GRAY };
    let m = text.measure(daemon_text, 13.0);
    let dx = row_x1 - m.width;
    scene.fill(Fill::NonZero, Affine::IDENTITY, dot_color, None, &Circle::new((dx - 12.0, y + 7.0), 4.0));
    text.draw_text(scene, daemon_text, dx, y, 13.0, TEXT_PRIMARY);
    y += 28.0;

    // 身份（标签左·值右·单行截断由 box 保证）
    text.draw_text(scene, t(MsgKey::DashboardAgentIdentity, locale), row_x0, y, 13.0, TEXT_MUTED);
    let identity = agent.identity.as_deref().unwrap_or(unknown);
    text.draw_text_in_box(
        scene, identity,
        row_x0 + 100.0, y, row_x1, y + 18.0,
        13.0, TEXT_PRIMARY, HAlign::Left(0.0),
    );
    y += 28.0;

    // 最近推理（标签左·值右·单行截断）
    text.draw_text(scene, t(MsgKey::DashboardAgentReasoning, locale), row_x0, y, 13.0, TEXT_MUTED);
    let reasoning = agent.last_reasoning.as_deref().unwrap_or(unknown);
    text.draw_text_in_box(
        scene, reasoning,
        row_x0 + 100.0, y, row_x1, y + 18.0,
        13.0, TEXT_PRIMARY, HAlign::Left(0.0),
    );

    y0 + card_h
}

// ─── 卡 3：最近动作 ─────────────────────────────────────────────────────────

fn draw_actions_card(
    scene: &mut Scene,
    state: &DashboardState,
    x0: f64,
    x1: f64,
    y0: f64,
    screen_h: f64,
    text: &mut TextRenderer,
) {
    let locale = state.locale;
    // 卡高 = 剩余到屏底（留底边距）·但至少容纳标题 + 一行
    let bottom = screen_h - EDGE_MARGIN;
    let min_h = CARD_PAD + 24.0 + ACTION_ROW_H + CARD_PAD;
    let card_h = (bottom - y0).max(min_h);
    let y_start = draw_card_shell(scene, t(MsgKey::DashboardCardActions, locale), x0, x1, y0, card_h, text);

    let row_x0 = x0 + CARD_PAD;
    let row_x1 = x1 - CARD_PAD;
    let card_bottom = y0 + card_h - CARD_PAD;

    if state.recent_actions.is_empty() {
        // 空态（弱文字·与标题左对齐）
        text.draw_text(scene, t(MsgKey::DashboardActionsEmpty, locale), row_x0, y_start, 13.0, TEXT_MUTED);
        return;
    }

    let mut y = y_start;
    for action in state.recent_actions.iter().take(MAX_ACTIONS) {
        if y + ACTION_ROW_H > card_bottom + ACTION_ROW_H {
            break; // 超出卡片可见高度·截断（一屏纪律）
        }
        // 左：描述（近黑·单行截断到时间标签左侧留白）+ 右：时间（弱文字）
        let time = &action.time_label;
        let time_w = if time.is_empty() { 0.0 } else { text.measure(time, 12.0).width + 12.0 };
        text.draw_text_in_box(
            scene, &action.description,
            row_x0, y, row_x1 - time_w, y + 18.0,
            13.0, TEXT_PRIMARY, HAlign::Left(0.0),
        );
        if !time.is_empty() {
            let m = text.measure(time, 12.0);
            text.draw_text(scene, time, row_x1 - m.width, y, 12.0, TEXT_MUTED);
        }
        y += ACTION_ROW_H;
    }
}

// ─── 测试（纯几何·不依赖 GPU/字体）────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_topbar_and_back_button() {
        let l = dashboard_layout(1920, 1080);
        assert_eq!((l.topbar.x0, l.topbar.y0, l.topbar.x1, l.topbar.y1), (0.0, 0.0, 1920.0, TOPBAR_H));
        // 返回按钮贴右边距·顶栏内垂直居中
        assert_eq!(l.back_button.x1, 1920.0 - EDGE_MARGIN);
        assert_eq!(l.back_button.x0, 1920.0 - EDGE_MARGIN - BACK_BTN_W);
        assert_eq!(l.back_button.y0, (TOPBAR_H - BACK_BTN_H) / 2.0);
    }

    #[test]
    fn hit_test_resolves_back_button() {
        let l = dashboard_layout(1920, 1080);
        let (bx, by) = (
            (l.back_button.x0 + l.back_button.x1) / 2.0,
            (l.back_button.y0 + l.back_button.y1) / 2.0,
        );
        assert_eq!(l.hit_test(bx, by), Some(DashboardHitElement::BackButton));
        // 内容区不命中
        assert_eq!(l.hit_test(960.0, 500.0), None);
    }
}
