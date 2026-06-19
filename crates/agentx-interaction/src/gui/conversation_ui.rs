//! 对话主界面 UI 场景构建（vello 场景·Linux-only）
//!
//! firstboot 完成后的全屏对话视觉：Mac 系统级质感（kent 钉死的唯一对标）。
//! 数据模型在 conversation.rs（跨平台），本文件只负责把 ConversationState
//! 画成 vello Scene + 提供 layout/hit-test（学 firstboot_ui 的「画在哪 = 点在哪」纪律：
//! draw 与 hit-test 共用 conversation_layout() 同一套坐标）。
//!
//! 三段式布局（自上而下）：
//!   顶部状态栏（0..52）  — 状态点 + agent 名 + 状态行
//!   消息区（52..h-72）   — 气泡自底向上排·最新贴输入条·无滚动 v1
//!   底部输入条（h-72..h）— 输入框 + 发送按钮
//!
//! 消息区两遍法（实现提示钉死）：先测量全部要画的气泡几何（自底向上累计 y），
//! 再统一绘制；每条消息 measure_wrapped / draw_text_wrapped 各调一次。

use vello::{
    kurbo::{Affine, Circle, Rect, RoundedRect},
    peniko::{Color, Fill},
    Scene,
};

use super::conversation::{ChatMessage, ChatRole, ConvFocus, ConversationState};
use super::i18n::{t, MsgKey};
use super::firstboot_ui::{draw_focus_ring, HitRect};
use super::style;
use super::text::{FontWeight, HAlign, TextRenderer, TEXT_MUTED, TEXT_PRIMARY, TEXT_WHITE};

// ─── Mac 调色板（本文件独立定义·与 firstboot_ui 可重复·注释写真实值）──────

/// 全屏画布底色·Mac 浅灰 rgb(242,242,247)
const BG_CANVAS: Color = Color::from_rgba8(242, 242, 247, 255);

/// 栏底/气泡白 rgb(255,255,255)（顶栏 / 输入条 / agent 气泡）
const BAR_WHITE: Color = Color::from_rgba8(255, 255, 255, 255);

/// 分割线灰 rgb(229,229,234)（顶栏底缘 / 输入条顶缘 1px 线）
const DIVIDER_GRAY: Color = Color::from_rgba8(229, 229, 234, 255);

/// 系统蓝 rgb(0,122,255)（Human 气泡 / 发送按钮可用态）
const ACCENT_BLUE: Color = Color::from_rgba8(0, 122, 255, 255);

/// 系统蓝·禁用观感 rgb(0,122,255) alpha 110（输入为空时的发送按钮）
const ACCENT_BLUE_DISABLED: Color = Color::from_rgba8(0, 122, 255, 110);

/// 系统蓝 hover 加深 rgb(0,106,225)（发送按钮可用态悬停）
const ACCENT_BLUE_HOVER: Color = Color::from_rgba8(0, 106, 225, 255);

/// 系统绿 rgb(52,199,89)（agent 在线状态点）
const ACCENT_GREEN: Color = Color::from_rgba8(52, 199, 89, 255);

/// 离线灰 rgb(174,174,178)（agent 离线状态点）
const OFFLINE_GRAY: Color = Color::from_rgba8(174, 174, 178, 255);

/// 边框灰 rgb(209,209,214)（输入框 / agent 气泡 / thinking 气泡描边）
const BORDER_GRAY: Color = Color::from_rgba8(209, 209, 214, 255);

/// 控件浅底 rgb(247,247,250)（输入框内填充）
const CONTROL_FILL: Color = Color::from_rgba8(247, 247, 250, 255);

/// 中性按钮灰底 rgb(229,229,234)（批准卡片【拒绝】按钮）
const NEUTRAL_BTN: Color = Color::from_rgba8(229, 229, 234, 255);

/// 中性按钮灰底·hover 加深 rgb(214,214,219)
const NEUTRAL_BTN_HOVER: Color = Color::from_rgba8(214, 214, 219, 255);

/// 高风险橙 rgb(255,149,0)（批准卡片左缘强调条 / 标题点·提示「高风险待批准」）
const ACCENT_WARN: Color = Color::from_rgba8(255, 149, 0, 255);

// ─── 布局常量（像素·写死对标 Mac）─────────────────────────────────────────

/// 顶部状态栏高度
const TOPBAR_H: f64 = 52.0;
/// 底部输入条高度
const INPUT_BAR_H: f64 = 72.0;
/// 屏幕左右边距（气泡贴边 / 输入框左起 / 发送按钮右收）
const EDGE_MARGIN: f64 = 24.0;
/// 输入框 / 发送按钮高度（输入条内垂直居中）
const CONTROL_H: f64 = 40.0;
/// 发送按钮宽度
const SEND_W: f64 = 72.0;
/// 输入框右缘到发送按钮左缘间距
const SEND_GAP: f64 = 12.0;
/// 输入框 / 发送按钮圆角半径
const CONTROL_RADIUS: f64 = 10.0;
/// 气泡内容最大宽 = 屏宽 × 此比例
const BUBBLE_MAX_W_RATIO: f64 = 0.56;
/// 气泡横向内边距（左右各）
const BUBBLE_PAD_X: f64 = 14.0;
/// 气泡纵向内边距（上下各）
const BUBBLE_PAD_Y: f64 = 10.0;
/// 气泡圆角半径
const BUBBLE_RADIUS: f64 = 14.0;
/// 相邻消息间距
const MSG_GAP: f64 = 12.0;
/// time_label 非空时多占的行高
const TIME_LABEL_EXTRA: f64 = 16.0;
/// thinking 占位气泡宽 / 高
const THINKING_W: f64 = 64.0;
const THINKING_H: f64 = 36.0;
/// T8：顶栏【系统健康】入口按钮宽 / 高（顶栏右侧·垂直居中）
const DASH_BTN_W: f64 = 96.0;
const DASH_BTN_H: f64 = 30.0;
/// 顶栏按钮圆角
const DASH_BTN_RADIUS: f64 = 8.0;

// ─── 布局结构体（draw 和 hit-test 唯一坐标来源）─────────────────────────────

/// 对话界面当前帧布局（所有矩形由 `conversation_layout()` 集中计算一次）
pub struct ConversationLayout {
    /// 顶部状态栏（0..52 全宽）
    pub topbar: HitRect,
    /// 消息区（顶栏底到输入条顶）
    pub message_area: HitRect,
    /// 底部输入条（h-72..h 全宽）
    pub input_bar: HitRect,
    /// 输入框（左 24 起·右到发送按钮左 12px·条内垂直居中高 40）
    pub input_box: HitRect,
    /// 发送按钮（右收 24px·宽 72 高 40·条内垂直居中）
    pub send_button: HitRect,
    /// T8：顶栏右侧【系统健康】入口按钮（点击切到 dashboard 一屏）。
    pub dashboard_button: HitRect,
    /// 顶栏【设置】入口按钮（系统健康左侧·点击重开首配向导重配网络/模型/身份）。
    pub settings_button: HitRect,
    /// 输入法中/英角标命中区（浮输入框右上·点击切中英·与 draw_ime_badge 同坐标）。
    pub ime_badge: HitRect,
}

/// 对话界面可命中的交互元素（命中测试结果）
#[derive(Debug, Clone, PartialEq)]
pub enum ConvHitElement {
    /// 输入框（点击聚焦）
    InputBox,
    /// 发送按钮
    SendButton,
    /// T0p2：批准卡片【批准】按钮（仅挂起批准时存在）。
    ApproveButton,
    /// T0p2：批准卡片【拒绝】按钮（仅挂起批准时存在）。
    RejectButton,
    /// T8：顶栏【系统健康】入口按钮（切到 dashboard 一屏）。
    DashboardButton,
    /// 顶栏【设置】入口按钮（重开首配向导·重配网络/模型/身份）。
    SettingsButton,
    /// 输入法中/英角标（点击切换中英·鼠标走·避开 macOS 拦 Ctrl+Space）。
    ImeBadge,
}

impl ConversationLayout {
    /// 命中测试：发送按钮优先于输入框（契约钉死的优先级）。
    /// 注意：挂起批准时改用 `approval_hit_test`（输入条被批准卡片替换）。
    pub fn hit_test(&self, px: f64, py: f64) -> Option<ConvHitElement> {
        if self.settings_button.contains(px, py) {
            return Some(ConvHitElement::SettingsButton);
        }
        if self.dashboard_button.contains(px, py) {
            return Some(ConvHitElement::DashboardButton);
        }
        if self.ime_badge.contains(px, py) {
            return Some(ConvHitElement::ImeBadge);
        }
        if self.send_button.contains(px, py) {
            return Some(ConvHitElement::SendButton);
        }
        if self.input_box.contains(px, py) {
            return Some(ConvHitElement::InputBox);
        }
        None
    }
}

/// T0p2：批准卡片按钮布局（draw 与 hit-test 同源·与 conversation_layout 共用屏宽/高）。
///
/// 挂起批准时，底部输入条区域被批准卡片占据：卡片占 input_bar 之上一块（高 APPROVAL_CARD_H），
/// 卡片内底部右侧并排两个按钮（拒绝在左·批准在右·Mac 风圆角）。
pub struct ApprovalLayout {
    /// 批准卡片外接矩形。
    pub card: HitRect,
    /// 【拒绝】按钮（左·中性灰底）。
    pub reject_button: HitRect,
    /// 【批准】按钮（右·系统蓝底·主行动）。
    pub approve_button: HitRect,
}

impl ApprovalLayout {
    /// 命中测试：批准/拒绝按钮（其余区域不命中）。
    pub fn hit_test(&self, px: f64, py: f64) -> Option<ConvHitElement> {
        if self.approve_button.contains(px, py) {
            return Some(ConvHitElement::ApproveButton);
        }
        if self.reject_button.contains(px, py) {
            return Some(ConvHitElement::RejectButton);
        }
        None
    }
}

/// 批准卡片总高（贴屏底·覆盖原输入条位置并向上扩展）。
const APPROVAL_CARD_H: f64 = 188.0;
/// 批准卡片内边距。
const APPROVAL_PAD: f64 = 20.0;
/// 批准/拒绝按钮宽 / 高。
const APPROVAL_BTN_W: f64 = 96.0;
const APPROVAL_BTN_H: f64 = 38.0;
/// 两按钮间距。
const APPROVAL_BTN_GAP: f64 = 12.0;

/// 计算批准卡片布局（挂起批准时调用·与渲染同源坐标）。
pub fn approval_layout(width: u32, height: u32) -> ApprovalLayout {
    let w = width as f64;
    let h = height as f64;

    let card = HitRect::new(0.0, h - APPROVAL_CARD_H, w, h);

    // 按钮在卡片底部右侧并排（批准最右·拒绝在批准左侧）。
    let btn_y1 = h - APPROVAL_PAD;
    let btn_y0 = btn_y1 - APPROVAL_BTN_H;
    let approve_x1 = w - EDGE_MARGIN;
    let approve_x0 = approve_x1 - APPROVAL_BTN_W;
    let reject_x1 = approve_x0 - APPROVAL_BTN_GAP;
    let reject_x0 = reject_x1 - APPROVAL_BTN_W;

    ApprovalLayout {
        card,
        reject_button: HitRect::new(reject_x0, btn_y0, reject_x1, btn_y1),
        approve_button: HitRect::new(approve_x0, btn_y0, approve_x1, btn_y1),
    }
}

/// 计算当前帧的完整布局（draw 与 hit-test 的唯一坐标来源）。
pub fn conversation_layout(width: u32, height: u32) -> ConversationLayout {
    let w = width as f64;
    let h = height as f64;

    let topbar = HitRect::new(0.0, 0.0, w, TOPBAR_H);
    let input_bar = HitRect::new(0.0, h - INPUT_BAR_H, w, h);
    let message_area = HitRect::new(0.0, TOPBAR_H, w, h - INPUT_BAR_H);

    // 输入框/发送按钮在输入条内垂直居中（(72-40)/2 = 上下各 16px）
    let ctl_y0 = h - INPUT_BAR_H + (INPUT_BAR_H - CONTROL_H) / 2.0;
    let ctl_y1 = ctl_y0 + CONTROL_H;

    let send_x1 = w - EDGE_MARGIN;
    let send_x0 = send_x1 - SEND_W;
    let send_button = HitRect::new(send_x0, ctl_y0, send_x1, ctl_y1);

    let input_box = HitRect::new(EDGE_MARGIN, ctl_y0, send_x0 - SEND_GAP, ctl_y1);

    // T8：顶栏右侧【系统健康】入口按钮（贴右边距·顶栏内垂直居中）
    let dash_y0 = (TOPBAR_H - DASH_BTN_H) / 2.0;
    let dash_x1 = w - EDGE_MARGIN;
    let dash_x0 = dash_x1 - DASH_BTN_W;
    let dashboard_button = HitRect::new(dash_x0, dash_y0, dash_x1, dash_y0 + DASH_BTN_H);

    // 【设置】按钮：系统健康左侧·同高·间距 8px（重开首配重配）。
    let set_x1 = dash_x0 - 8.0;
    let set_x0 = set_x1 - DASH_BTN_W;
    let settings_button = HitRect::new(set_x0, dash_y0, set_x1, dash_y0 + DASH_BTN_H);

    // 中/英角标命中区（浮在输入框右上·与 draw_ime_badge 同坐标·点击切中英）。
    let ime_badge = HitRect::new(input_box.x1 - 44.0, ctl_y0 - 30.0, input_box.x1, ctl_y0 - 2.0);

    ConversationLayout {
        topbar,
        message_area,
        input_bar,
        input_box,
        send_button,
        dashboard_button,
        settings_button,
        ime_badge,
    }
}

// ─── 公共入口 ─────────────────────────────────────────────────────────────

/// 根据 `ConversationState` 构建 vello 对话界面场景。
///
/// 调用方按帧调用，传入当前状态即可；场景完整重建（无增量）。
///
/// # 参数
/// - `state`：当前对话状态
/// - `width` / `height`：渲染目标分辨率（像素）
/// - `text`：TextRenderer 引用（每帧复用·不重建 FontSystem）
pub fn build_conversation_scene(
    state: &ConversationState,
    width: u32,
    height: u32,
    text: &mut TextRenderer,
    hovered: Option<&ConvHitElement>,
) -> Scene {
    let mut scene = Scene::new();
    let layout = conversation_layout(width, height);
    let w = width as f64;
    let h = height as f64;

    // 1. 全屏浅灰画布
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        BG_CANVAS,
        None,
        &Rect::new(0.0, 0.0, w, h),
    );

    // 2. 消息区（自底向上·先测量后绘制两遍法）
    draw_messages(&mut scene, &layout, state, w, text);

    // 3. 顶部状态栏
    draw_topbar(&mut scene, &layout, state, text, hovered);

    // 4. 底部：挂起批准时画批准卡片（替换输入条）；否则画输入条。
    if let Some(view) = &state.pending_approval {
        draw_approval_card(&mut scene, view, state.locale, w, h, text, hovered);
    } else {
        draw_input_bar(&mut scene, &layout, state, text, hovered);
    }

    // 5. T6 键盘焦点环（当前焦点元素外缘·Mac 风蓝色）。
    if let Some(focus) = state.focus {
        if let Some((rect, radius)) = conv_focus_rect(focus, &layout, width, height) {
            draw_focus_ring(&mut scene, &rect, radius);
        }
    }

    scene
}

/// 把对话焦点元素映射到命中矩形 + 焦点环圆角（焦点环绘制用）。
/// 挂起批准时批准/拒绝按钮坐标来自 approval_layout（与渲染同源）。
fn conv_focus_rect(
    focus: ConvFocus,
    layout: &ConversationLayout,
    width: u32,
    height: u32,
) -> Option<(HitRect, f64)> {
    match focus {
        ConvFocus::InputBox => Some((layout.input_box, CONTROL_RADIUS)),
        ConvFocus::SendButton => Some((layout.send_button, CONTROL_RADIUS)),
        ConvFocus::DashboardButton => Some((layout.dashboard_button, DASH_BTN_RADIUS)),
        ConvFocus::ApproveButton => {
            let a = approval_layout(width, height);
            Some((a.approve_button, CONTROL_RADIUS))
        }
        ConvFocus::RejectButton => {
            let a = approval_layout(width, height);
            Some((a.reject_button, CONTROL_RADIUS))
        }
    }
}

// ─── T0p2 高风险动作批准卡片 ─────────────────────────────────────────────────

/// 绘制 guarded 模式高风险动作批准卡片（贴屏底·覆盖输入条位置）。
///
/// Mac 风：白底卡片 + 顶部 1px 分割线 + 左缘高风险橙强调条 + 标题/动作/参数/提示 +
/// 底部右侧【拒绝】（中性灰）+【批准】（系统蓝）两按钮。批准/拒绝坐标来自 approval_layout（同源）。
fn draw_approval_card(
    scene: &mut Scene,
    view: &super::conversation::PendingApprovalView,
    locale: super::i18n::Locale,
    w: f64,
    h: f64,
    text: &mut TextRenderer,
    hovered: Option<&ConvHitElement>,
) {
    let layout = approval_layout(w as u32, h as u32);
    let card = &layout.card;

    // Mac 风浮层上沿软阴影：底部停靠的审批浮层悬在消息列表之上，
    // 在面板顶缘之上画一层真高斯软阴影（向上偏移），营造「浮起」层次，
    // 替代单根 1px 硬分割线的扁平观感。
    scene.draw_blurred_rounded_rect(
        Affine::IDENTITY,
        Rect::new(card.x0, card.y0 - 8.0, card.x1, card.y0 + 8.0),
        Color::from_rgba8(0, 0, 0, 45),
        0.0,
        12.0,
    );

    // 白底卡片 + 顶部 1px 发丝线分割线
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        BAR_WHITE,
        None,
        &Rect::new(card.x0, card.y0, card.x1, card.y1),
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        style::HAIRLINE,
        None,
        &Rect::new(card.x0, card.y0, card.x1, card.y0 + 1.0),
    );
    // 左缘高风险橙强调条（4px 宽·提示这是需谨慎的高风险动作）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ACCENT_WARN,
        None,
        &Rect::new(card.x0, card.y0 + 1.0, card.x0 + 4.0, card.y1),
    );

    let text_x = card.x0 + APPROVAL_PAD;
    let mut y = card.y0 + APPROVAL_PAD;

    // 标题（15px Semibold·近黑·前置橙点）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ACCENT_WARN,
        None,
        &Circle::new((text_x + 4.0, y + 9.0), 4.0),
    );
    text.draw_text(
        scene,
        t(MsgKey::ApprovalCardTitle, locale),
        text_x + 16.0,
        y,
        15.0,
        TEXT_PRIMARY,
    );
    y += 26.0;

    // 动作行：「动作：<tool>」（13px·近黑）
    let action_line = format!(
        "{}: {}",
        t(MsgKey::ApprovalCardActionLabel, locale),
        view.tool
    );
    text.draw_text(scene, &action_line, text_x, y, 13.0, TEXT_PRIMARY);
    y += 22.0;

    // 参数行：「参数：<summary>」（12px·弱文字·单行截断由 summary 保证）
    let args_line = format!(
        "{}: {}",
        t(MsgKey::ApprovalCardArgsLabel, locale),
        view.summary
    );
    text.draw_text_in_box(
        scene,
        &args_line,
        text_x,
        y,
        card.x1 - APPROVAL_PAD,
        y + 18.0,
        12.0,
        TEXT_MUTED,
        HAlign::Left(0.0),
    );
    y += 22.0;

    // 提示行（12px·弱文字·说明「批准后才执行」）
    text.draw_text_in_box(
        scene,
        t(MsgKey::ApprovalCardHint, locale),
        text_x,
        y,
        card.x1 - APPROVAL_PAD,
        y + 18.0,
        12.0,
        TEXT_MUTED,
        HAlign::Left(0.0),
    );

    // 【拒绝】按钮（中性灰底·近黑字·hover 加深）
    let rb = &layout.reject_button;
    let reject_hovered = matches!(hovered, Some(ConvHitElement::RejectButton));
    let reject_color = if reject_hovered { NEUTRAL_BTN_HOVER } else { NEUTRAL_BTN };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        reject_color,
        None,
        &RoundedRect::new(rb.x0, rb.y0, rb.x1, rb.y1, CONTROL_RADIUS),
    );
    text.draw_text_in_box_w(
        scene,
        t(MsgKey::ApprovalBtnReject, locale),
        rb.x0,
        rb.y0,
        rb.x1,
        rb.y1,
        14.0,
        TEXT_PRIMARY,
        HAlign::Center,
        FontWeight::Semibold,
    );

    // 【批准】按钮（系统蓝实底·白字·主行动·hover 加深）
    let ab = &layout.approve_button;
    let approve_hovered = matches!(hovered, Some(ConvHitElement::ApproveButton));
    let approve_color = if approve_hovered { ACCENT_BLUE_HOVER } else { ACCENT_BLUE };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        approve_color,
        None,
        &RoundedRect::new(ab.x0, ab.y0, ab.x1, ab.y1, CONTROL_RADIUS),
    );
    text.draw_text_in_box_w(
        scene,
        t(MsgKey::ApprovalBtnApprove, locale),
        ab.x0,
        ab.y0,
        ab.x1,
        ab.y1,
        14.0,
        TEXT_WHITE,
        HAlign::Center,
        FontWeight::Semibold,
    );
}

// ─── 顶部状态栏 ───────────────────────────────────────────────────────────

fn draw_topbar(
    scene: &mut Scene,
    layout: &ConversationLayout,
    state: &ConversationState,
    text: &mut TextRenderer,
    hovered: Option<&ConvHitElement>,
) {
    let bar = &layout.topbar;

    // 白底 + 底部 1px 分割线
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        BAR_WHITE,
        None,
        &Rect::new(bar.x0, bar.y0, bar.x1, bar.y1),
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        DIVIDER_GRAY,
        None,
        &Rect::new(bar.x0, bar.y1 - 1.0, bar.x1, bar.y1),
    );

    // 状态点（左 24px 起·直径 8 半径 4·圆心 y=26·在线绿/离线灰）
    let dot_color = if state.agent_online { ACCENT_GREEN } else { OFFLINE_GRAY };
    let dot_cx = EDGE_MARGIN + 4.0;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        dot_color,
        None,
        &Circle::new((dot_cx, 26.0), 4.0),
    );

    // agent 名（状态点右缘再右 10px·16px Semibold 近黑·顶栏内垂直居中）
    let name_x = dot_cx + 4.0 + 10.0;
    let name_m = text.draw_text_in_box_w(
        scene, &state.agent_name,
        name_x, bar.y0, bar.x1, bar.y1,
        16.0, TEXT_PRIMARY, HAlign::Left(0.0), FontWeight::Semibold,
    );

    // 状态行（agent 名右 12px·12px 弱文字·顶栏内垂直居中·右收到【设置】按钮左侧留白）
    let status_x = name_x + name_m.width + 12.0;
    text.draw_text_in_box(
        scene, &state.status_line,
        status_x, bar.y0, layout.settings_button.x0 - 12.0, bar.y1,
        12.0, TEXT_MUTED, HAlign::Left(0.0),
    );

    // 【设置】入口按钮（系统健康左侧·中性灰底·近黑字·hover 加深·点击重开首配重配）。
    let sb = &layout.settings_button;
    let set_hovered = matches!(hovered, Some(ConvHitElement::SettingsButton));
    let set_color = if set_hovered { NEUTRAL_BTN_HOVER } else { NEUTRAL_BTN };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        set_color,
        None,
        &RoundedRect::new(sb.x0, sb.y0, sb.x1, sb.y1, DASH_BTN_RADIUS),
    );
    text.draw_text_in_box_w(
        scene, t(MsgKey::SettingsOpen, state.locale),
        sb.x0, sb.y0, sb.x1, sb.y1,
        12.0, TEXT_PRIMARY, HAlign::Center, FontWeight::Semibold,
    );

    // T8：顶栏右侧【系统健康】入口按钮（中性灰底·近黑字·hover 加深）
    let db = &layout.dashboard_button;
    let dash_hovered = matches!(hovered, Some(ConvHitElement::DashboardButton));
    let dash_color = if dash_hovered { NEUTRAL_BTN_HOVER } else { NEUTRAL_BTN };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        dash_color,
        None,
        &RoundedRect::new(db.x0, db.y0, db.x1, db.y1, DASH_BTN_RADIUS),
    );
    text.draw_text_in_box_w(
        scene, t(MsgKey::DashboardOpen, state.locale),
        db.x0, db.y0, db.x1, db.y1,
        12.0, TEXT_PRIMARY, HAlign::Center, FontWeight::Semibold,
    );
}

// ─── 底部输入条 ───────────────────────────────────────────────────────────

fn draw_input_bar(
    scene: &mut Scene,
    layout: &ConversationLayout,
    state: &ConversationState,
    text: &mut TextRenderer,
    hovered: Option<&ConvHitElement>,
) {
    let bar = &layout.input_bar;

    // 白底 + 顶部 1px 分割线
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        BAR_WHITE,
        None,
        &Rect::new(bar.x0, bar.y0, bar.x1, bar.y1),
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        DIVIDER_GRAY,
        None,
        &Rect::new(bar.x0, bar.y0, bar.x1, bar.y0 + 1.0),
    );

    // 输入框：控件浅底填充 + 真 1px 发丝线描边（替掉「外框填充 + 内缩白底」伪边框·细而齐）
    let ib = &layout.input_box;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        CONTROL_FILL,
        None,
        &RoundedRect::new(ib.x0, ib.y0, ib.x1, ib.y1, CONTROL_RADIUS),
    );
    style::draw_hairline_border(
        scene,
        &Rect::new(ib.x0, ib.y0, ib.x1, ib.y1),
        CONTROL_RADIUS,
        BORDER_GRAY,
    );

    if state.input_buffer.is_empty() {
        // 空缓冲 → placeholder（弱文字·左内边距 14px·盒内垂直居中）
        text.draw_text_in_box(
            scene, t(MsgKey::ConversationInputPlaceholder, state.locale),
            ib.x0, ib.y0, ib.x1, ib.y1,
            14.0, TEXT_MUTED, HAlign::Left(14.0),
        );
    } else {
        // 输入回显（近黑·左内边距 14px）。光标与选区高亮由 shell 的 draw_input_overlay
        // 依 TextField（cosmic-text）真实光标/选区位置画在文字层上（支持点击定位/方向键移动/选区），
        // 故这里不再画"文字末尾"的固定光标。
        let _ = text.draw_text_in_box(
            scene, &state.input_buffer,
            ib.x0, ib.y0, ib.x1, ib.y1,
            14.0, TEXT_PRIMARY, HAlign::Left(14.0),
        );
    }

    // 发送按钮（trim 非空 = 系统蓝实底·空 = 蓝 alpha 110 禁用观感·白字「发送」·可用态 hover 加深）
    let sb = &layout.send_button;
    let send_hovered = matches!(hovered, Some(ConvHitElement::SendButton));
    let btn_color = if state.input_buffer.trim().is_empty() {
        ACCENT_BLUE_DISABLED
    } else if send_hovered {
        ACCENT_BLUE_HOVER
    } else {
        ACCENT_BLUE
    };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        btn_color,
        None,
        &RoundedRect::new(sb.x0, sb.y0, sb.x1, sb.y1, CONTROL_RADIUS),
    );
    text.draw_text_in_box_w(
        scene, t(MsgKey::ConversationSendButton, state.locale),
        sb.x0, sb.y0, sb.x1, sb.y1,
        14.0, TEXT_WHITE, HAlign::Center, FontWeight::Semibold,
    );
}

// ─── 消息区（自底向上两遍法）──────────────────────────────────────────────

/// 单条消息（或 thinking 占位）的预计算绘制几何（测量遍产出·绘制遍消费）
struct MsgGeom<'a> {
    /// None = thinking 占位气泡
    msg: Option<&'a ChatMessage>,
    /// 气泡外接矩形（System 消息时即文字外接矩形）
    bubble: HitRect,
    /// 时间标签文字顶部 y（time_label 非空时 Some）
    time_top_y: Option<f64>,
}

/// 右键命中：返回光标下消息气泡的文本（用于「复制消息」·只读文本面也能复制）。
/// 镜像 draw_messages 的测量遍几何（自底向上累计 y）·thinking 占位无文本跳过。
pub fn message_bubble_at(
    state: &ConversationState,
    width: u32,
    height: u32,
    text: &mut TextRenderer,
    px: f64,
    py: f64,
) -> Option<String> {
    let layout = conversation_layout(width, height);
    let w = width as f64;
    let area = &layout.message_area;
    let max_content_w = w * BUBBLE_MAX_W_RATIO;
    let stop_y = area.y0 + 8.0;
    let mut cursor_y = area.y1 - 16.0;
    if state.agent_thinking {
        let top = cursor_y - THINKING_H;
        if top < stop_y {
            return None;
        }
        cursor_y = top - MSG_GAP;
    }
    for msg in state.messages.iter().rev() {
        let has_time = !msg.time_label.is_empty();
        let label_extra = if has_time { TIME_LABEL_EXTRA } else { 0.0 };
        let bubble_bottom = cursor_y - label_extra;
        let (bubble, top) = match msg.role {
            ChatRole::System => {
                let m = text.measure_wrapped(&msg.text, 12.0, max_content_w, FontWeight::Regular);
                let top = bubble_bottom - m.line_height;
                let x0 = (w - m.width) / 2.0;
                (HitRect::new(x0, top, x0 + m.width, bubble_bottom), top)
            }
            ChatRole::Agent | ChatRole::Human => {
                let m = text.measure_wrapped(&msg.text, 14.0, max_content_w, FontWeight::Regular);
                let bubble_w = m.width + BUBBLE_PAD_X * 2.0;
                let bubble_h = m.line_height + BUBBLE_PAD_Y * 2.0;
                let top = bubble_bottom - bubble_h;
                let (x0, x1) = if msg.role == ChatRole::Agent {
                    (EDGE_MARGIN, EDGE_MARGIN + bubble_w)
                } else {
                    (w - EDGE_MARGIN - bubble_w, w - EDGE_MARGIN)
                };
                (HitRect::new(x0, top, x1, bubble_bottom), top)
            }
        };
        if top < stop_y {
            return None;
        }
        if bubble.contains(px, py) {
            return Some(msg.text.clone());
        }
        cursor_y = top - MSG_GAP;
    }
    None
}

fn draw_messages(
    scene: &mut Scene,
    layout: &ConversationLayout,
    state: &ConversationState,
    w: f64,
    text: &mut TextRenderer,
) {
    let area = &layout.message_area;
    let max_content_w = w * BUBBLE_MAX_W_RATIO;
    // 气泡顶部越过消息区顶 +8px 即停止（更早的消息不画·无滚动 v1）
    let stop_y = area.y0 + 8.0;

    // ── 第一遍：测量（自底向上累计 y·最新一条贴输入条上方 16px）
    let mut geoms: Vec<MsgGeom> = Vec::new();
    let mut cursor_y = area.y1 - 16.0;

    'measure: {
        // thinking 占位在最底部（先于最新消息·agent 侧 64×36）
        if state.agent_thinking {
            let top = cursor_y - THINKING_H;
            if top < stop_y {
                break 'measure;
            }
            geoms.push(MsgGeom {
                msg: None,
                bubble: HitRect::new(EDGE_MARGIN, top, EDGE_MARGIN + THINKING_W, cursor_y),
                time_top_y: None,
            });
            cursor_y = top - MSG_GAP;
        }

        // 消息从最新（尾部）往最旧叠
        for msg in state.messages.iter().rev() {
            // time_label 非空时多占 16px 行高（标签在气泡正下 2px 处）
            let has_time = !msg.time_label.is_empty();
            let label_extra = if has_time { TIME_LABEL_EXTRA } else { 0.0 };
            let bubble_bottom = cursor_y - label_extra;

            let (bubble, top) = match msg.role {
                // System：不画气泡·12px 弱文字水平居中（外接矩形即文字框）
                ChatRole::System => {
                    let m = text.measure_wrapped(&msg.text, 12.0, max_content_w, FontWeight::Regular);
                    let top = bubble_bottom - m.line_height;
                    let x0 = (w - m.width) / 2.0;
                    (HitRect::new(x0, top, x0 + m.width, bubble_bottom), top)
                }
                // Agent / Human：文本外接框 + 横向各 14px 纵向各 10px 内边距
                ChatRole::Agent | ChatRole::Human => {
                    let m = text.measure_wrapped(&msg.text, 14.0, max_content_w, FontWeight::Regular);
                    let bubble_w = m.width + BUBBLE_PAD_X * 2.0;
                    let bubble_h = m.line_height + BUBBLE_PAD_Y * 2.0;
                    let top = bubble_bottom - bubble_h;
                    let (x0, x1) = if msg.role == ChatRole::Agent {
                        // Agent：气泡左缘贴 x=24
                        (EDGE_MARGIN, EDGE_MARGIN + bubble_w)
                    } else {
                        // Human：气泡右缘贴 x=w-24（向左生长）
                        (w - EDGE_MARGIN - bubble_w, w - EDGE_MARGIN)
                    };
                    (HitRect::new(x0, top, x1, bubble_bottom), top)
                }
            };

            if top < stop_y {
                break 'measure;
            }
            geoms.push(MsgGeom {
                msg: Some(msg),
                bubble,
                time_top_y: has_time.then_some(bubble_bottom + 2.0),
            });
            cursor_y = top - MSG_GAP;
        }
    }

    // ── 第二遍：绘制（几何全部来自测量遍·每条 draw_text_wrapped 仅一次）
    for g in &geoms {
        let b = &g.bubble;
        match g.msg {
            // thinking 占位气泡
            None => draw_thinking_bubble(scene, b),

            Some(msg) => match msg.role {
                // Agent：白底 + 极淡软阴影 + 真 1px 发丝线描边·近黑文字（Mac 气泡浮起感）
                ChatRole::Agent => {
                    style::draw_soft_shadow(
                        scene,
                        &Rect::new(b.x0, b.y0, b.x1, b.y1),
                        BUBBLE_RADIUS,
                        style::Elevation::Card,
                    );
                    scene.fill(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        BAR_WHITE,
                        None,
                        &RoundedRect::new(b.x0, b.y0, b.x1, b.y1, BUBBLE_RADIUS),
                    );
                    style::draw_hairline_border(
                        scene,
                        &Rect::new(b.x0, b.y0, b.x1, b.y1),
                        BUBBLE_RADIUS,
                        BORDER_GRAY,
                    );
                    text.draw_text_wrapped(
                        scene, &msg.text,
                        b.x0 + BUBBLE_PAD_X, b.y0 + BUBBLE_PAD_Y,
                        max_content_w, 14.0, TEXT_PRIMARY, FontWeight::Regular,
                    );
                }
                // Human：系统蓝实底·白文字（极淡软阴影·浮起感）
                ChatRole::Human => {
                    style::draw_soft_shadow(
                        scene,
                        &Rect::new(b.x0, b.y0, b.x1, b.y1),
                        BUBBLE_RADIUS,
                        style::Elevation::Card,
                    );
                    scene.fill(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        ACCENT_BLUE,
                        None,
                        &RoundedRect::new(b.x0, b.y0, b.x1, b.y1, BUBBLE_RADIUS),
                    );
                    text.draw_text_wrapped(
                        scene, &msg.text,
                        b.x0 + BUBBLE_PAD_X, b.y0 + BUBBLE_PAD_Y,
                        max_content_w, 14.0, TEXT_WHITE, FontWeight::Regular,
                    );
                }
                // System：无气泡·12px 弱文字（矩形已是文字外接框）
                ChatRole::System => {
                    text.draw_text_wrapped(
                        scene, &msg.text,
                        b.x0, b.y0,
                        max_content_w, 12.0, TEXT_MUTED, FontWeight::Regular,
                    );
                }
            },
        }

        // 时间标签（气泡正下 2px·11px 弱文字·与气泡同侧对齐）
        if let (Some(top_y), Some(msg)) = (g.time_top_y, g.msg) {
            match msg.role {
                // Human：右对齐到气泡右缘（需测宽）
                ChatRole::Human => {
                    let tm = text.measure(&msg.time_label, 11.0);
                    text.draw_text(scene, &msg.time_label, b.x1 - tm.width, top_y, 11.0, TEXT_MUTED);
                }
                // Agent：左对齐到气泡左缘
                ChatRole::Agent => {
                    text.draw_text(scene, &msg.time_label, b.x0, top_y, 11.0, TEXT_MUTED);
                }
                // System：与居中文字同心（水平居中）
                ChatRole::System => {
                    let cx = (b.x0 + b.x1) / 2.0;
                    text.draw_text_centered(scene, &msg.time_label, cx, top_y, 11.0, TEXT_MUTED);
                }
            }
        }
    }
}

/// thinking 占位气泡（agent 侧 64×36·白底灰描边·内三个弱灰圆点横排居中）
fn draw_thinking_bubble(scene: &mut Scene, rect: &HitRect) {
    // 白底 + 极淡软阴影 + 真 1px 发丝线描边（同 agent 气泡·Mac 浮起感）
    style::draw_soft_shadow(
        scene,
        &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1),
        BUBBLE_RADIUS,
        style::Elevation::Card,
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        BAR_WHITE,
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, BUBBLE_RADIUS),
    );
    style::draw_hairline_border(
        scene,
        &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1),
        BUBBLE_RADIUS,
        BORDER_GRAY,
    );

    // 三个半径 3px 圆点（弱灰·横排居中·圆心间距 10px）
    let cx = (rect.x0 + rect.x1) / 2.0;
    let cy = (rect.y0 + rect.y1) / 2.0;
    for dx in [-10.0, 0.0, 10.0] {
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            TEXT_MUTED,
            None,
            &Circle::new((cx + dx, cy), 3.0),
        );
    }
}

// ─── 测试（纯几何·不依赖 GPU/字体）────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// 布局几何：三段分区 + 输入框/发送按钮位置符合规格（1920×1080）
    #[test]
    fn layout_partitions_screen_correctly() {
        let l = conversation_layout(1920, 1080);
        // 顶栏 0..52 全宽
        assert_eq!((l.topbar.x0, l.topbar.y0, l.topbar.x1, l.topbar.y1), (0.0, 0.0, 1920.0, 52.0));
        // 消息区 52..(h-72)
        assert_eq!((l.message_area.y0, l.message_area.y1), (52.0, 1008.0));
        // 输入条 (h-72)..h
        assert_eq!((l.input_bar.y0, l.input_bar.y1), (1008.0, 1080.0));
        // 发送按钮：右收 24·宽 72 高 40·条内垂直居中
        assert_eq!((l.send_button.x0, l.send_button.x1), (1920.0 - 24.0 - 72.0, 1920.0 - 24.0));
        assert_eq!((l.send_button.y0, l.send_button.y1), (1024.0, 1064.0));
        // 输入框：左 24 起·右到发送按钮左 12px
        assert_eq!((l.input_box.x0, l.input_box.x1), (24.0, l.send_button.x0 - 12.0));
        assert_eq!((l.input_box.y0, l.input_box.y1), (1024.0, 1064.0));
    }

    /// 命中测试：发送按钮命中 / 输入框命中 / 空白区不命中
    #[test]
    fn hit_test_resolves_elements() {
        let l = conversation_layout(1920, 1080);
        // 发送按钮中心
        let (sx, sy) = ((l.send_button.x0 + l.send_button.x1) / 2.0, (l.send_button.y0 + l.send_button.y1) / 2.0);
        assert_eq!(l.hit_test(sx, sy), Some(ConvHitElement::SendButton));
        // 输入框中心
        let (ix, iy) = ((l.input_box.x0 + l.input_box.x1) / 2.0, (l.input_box.y0 + l.input_box.y1) / 2.0);
        assert_eq!(l.hit_test(ix, iy), Some(ConvHitElement::InputBox));
        // 消息区中心 = 不命中
        assert_eq!(l.hit_test(960.0, 500.0), None);
    }

    /// T0p2：批准卡片按钮布局——批准最右、拒绝在其左，hit-test 命中各自按钮
    #[test]
    fn approval_layout_buttons_and_hit_test() {
        let a = approval_layout(1920, 1080);
        // 批准按钮贴右边距，拒绝在批准左侧
        assert_eq!(a.approve_button.x1, 1920.0 - EDGE_MARGIN);
        assert!(a.reject_button.x1 < a.approve_button.x0, "拒绝应在批准左侧");
        // 卡片占屏底
        assert_eq!((a.card.x0, a.card.x1, a.card.y1), (0.0, 1920.0, 1080.0));

        // 命中各按钮中心
        let (ax, ay) = (
            (a.approve_button.x0 + a.approve_button.x1) / 2.0,
            (a.approve_button.y0 + a.approve_button.y1) / 2.0,
        );
        assert_eq!(a.hit_test(ax, ay), Some(ConvHitElement::ApproveButton));
        let (rx, ry) = (
            (a.reject_button.x0 + a.reject_button.x1) / 2.0,
            (a.reject_button.y0 + a.reject_button.y1) / 2.0,
        );
        assert_eq!(a.hit_test(rx, ry), Some(ConvHitElement::RejectButton));
        // 卡片空白区不命中
        assert_eq!(a.hit_test(100.0, a.card.y0 + 10.0), None);
    }
}

/// 选区高亮色（系统蓝·半透明·画在输入文字层上标示选中区）。
const SELECTION_BLUE: Color = Color::from_rgba8(0, 122, 255, 70);

/// 在底部输入条内画文本编辑光标 + 选区高亮。坐标由 shell 从 TextField（cosmic-text）取，
/// 相对「文字起点」（x=0 为首字符）；本函数加输入框左内边距 14px 偏移到屏幕坐标。
/// `caret_x` = 光标相对文字起点像素 x；`sel` = 选区相对 x 区间（None=无选区）。
/// 与 build_conversation_scene 的输入回显（左内边距 14·盒内垂直居中）对齐。
/// 输入法中/英角标 + 切换提示——浮在输入框右上角。
/// 中文=系统蓝底白字「中」·英文=浅灰底深字「英」·左侧「Ctrl Space ⇄」弱字提示让切换可知。
pub fn draw_ime_badge(
    scene: &mut Scene,
    text: &mut TextRenderer,
    width: u32,
    height: u32,
    chinese: bool,
) {
    let layout = conversation_layout(width, height);
    let ib = &layout.input_box;

    let label = if chinese { "中" } else { "英" };
    let label_size = 13.0f32;
    let lw = text.measure(label, label_size).width;
    let pill_w = lw + 16.0;
    let pill_h = 22.0;
    let pill_x1 = ib.x1; // 贴输入框右缘
    let pill_x0 = pill_x1 - pill_w;
    let pill_y1 = ib.y0 - 6.0; // 浮在输入框上方
    let pill_y0 = pill_y1 - pill_h;

    // 切换提示（pill 左侧·弱灰小字）·点击角标即切（鼠标走·不依赖 Ctrl+Space 被宿主拦的快捷键）。
    let hint = "点击切换 ⇄";
    let hint_size = 11.0f32;
    let hint_w = text.measure(hint, hint_size).width;
    text.draw_text(
        scene,
        hint,
        pill_x0 - 8.0 - hint_w,
        pill_y0 + 4.0,
        hint_size,
        TEXT_MUTED,
    );

    // pill 背景。
    let bg = if chinese { ACCENT_BLUE } else { Color::from_rgba8(229, 229, 234, 255) };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        bg,
        None,
        &RoundedRect::new(pill_x0, pill_y0, pill_x1, pill_y1, pill_h / 2.0),
    );
    // 标签字（中文白字 / 英文深字·水平居中）。
    let fg = if chinese { TEXT_WHITE } else { TEXT_PRIMARY };
    text.draw_text(
        scene,
        label,
        pill_x0 + (pill_w - lw) / 2.0,
        pill_y0 + 3.0,
        label_size,
        fg,
    );
}

pub fn draw_input_overlay(
    scene: &mut Scene,
    width: u32,
    height: u32,
    caret_x: f32,
    sel: Option<(f32, f32)>,
) {
    let layout = conversation_layout(width, height);
    let ib = &layout.input_box;
    let text_x = ib.x0 + 14.0;
    let cy = (ib.y0 + ib.y1) / 2.0;
    if let Some((a, b)) = sel {
        let (a, b) = (a.min(b) as f64, a.max(b) as f64);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            SELECTION_BLUE,
            None,
            &Rect::new(text_x + a, cy - 9.0, text_x + b, cy + 9.0),
        );
    }
    let cx = text_x + caret_x as f64;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        TEXT_PRIMARY,
        None,
        &Rect::new(cx, cy - 9.0, cx + 2.0, cy + 9.0),
    );
}
