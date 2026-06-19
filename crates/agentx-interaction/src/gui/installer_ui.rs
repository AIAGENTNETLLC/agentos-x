//! 安装引导 UI 场景构建（vello 场景·Linux-only）
//!
//! 用 InstallerState 数据模型驱动 vello Scene 构建，五页 macOS 安装助理风格：
//! Welcome（logo + 语言选择）/ DiskSelect（磁盘卡列表）/ Confirm（摘要 + 红警告条）/
//! Progress（进度条·不可取消）/ Complete（绿勾完成页）。
//!
//! 坐标唯一源纪律（学 firstboot_ui G2）：交互元素（按钮 / 语言行 / 磁盘卡）的
//! 几何公式只在 installer_layout() 计算一次，draw 与 hit-test 共同消费，
//! 确保「画在哪 = 点在哪」；纯展示元素（logo / 标题 / 进度条）就地基于 card 推导
//! （同 firstboot_ui draw_step_done 的先例：无交互不进 layout）。
//!
//! 全部文字真实测宽（draw_text_centered(_w) / draw_text_in_box(_w) / measure_w），
//! 不使用 chars().count()*N 估算式居中。

use vello::{
    kurbo::{Affine, Circle, Rect, RoundedRect},
    peniko::{Color, Fill},
    Scene,
};

use super::firstboot_ui::{draw_focus_ring, HitRect};
use super::style;
use super::i18n::{t, Locale, MsgKey};
use super::installer::{DiskInfo, InstallerFocus, InstallerState, InstallerStep};
use super::text::{FontWeight, HAlign, TextRenderer, TEXT_MUTED, TEXT_PRIMARY, TEXT_WHITE};

// ─── 可交互元素标识 ────────────────────────────────────────────────────────

/// 安装引导当前步骤可命中的交互元素（命中测试结果）
#[derive(Debug, Clone, PartialEq)]
pub enum InstallerHitElement {
    /// 「继续 / 开始安装」主按钮
    NextButton,
    /// 「返回」次按钮
    PrevButton,
    /// 语言行（Welcome 页·index 对应 InstallerState.languages）
    LanguageRow(usize),
    /// 磁盘卡（DiskSelect 页·index 对应 InstallerState.disks）
    DiskCard(usize),
}

// ─── 布局结构体（draw 和 hit-test 唯一坐标来源）─────────────────────────────

/// 当前帧的完整布局信息（draw 函数消费它绘制·hit-test 函数消费它判断命中）。
///
/// hit 列表按 step 门控：Welcome 才有 language_rows、DiskSelect 才有 disk_cards、
/// Progress/Complete 无按钮、Welcome 无 prev。
pub struct InstallerLayout {
    /// 居中白卡边界
    pub card: HitRect,
    /// 「继续 / 开始安装」主按钮（Welcome/DiskSelect/Confirm 可见）
    pub next_button: Option<HitRect>,
    /// 「返回」次按钮（DiskSelect/Confirm 可见·Welcome 无）
    pub prev_button: Option<HitRect>,
    /// 语言行（仅 Welcome 非空·与 languages 等长）
    pub language_rows: Vec<HitRect>,
    /// 磁盘卡（仅 DiskSelect 非空·与 disks 等长）
    pub disk_cards: Vec<HitRect>,
}

impl InstallerLayout {
    /// 命中测试：给定屏幕坐标 (px, py)，返回命中的交互元素（如有）。
    ///
    /// 优先级：按钮 > 语言行 > 磁盘卡。
    pub fn hit_test(&self, px: f64, py: f64) -> Option<InstallerHitElement> {
        if let Some(r) = &self.next_button {
            if r.contains(px, py) { return Some(InstallerHitElement::NextButton); }
        }
        if let Some(r) = &self.prev_button {
            if r.contains(px, py) { return Some(InstallerHitElement::PrevButton); }
        }
        for (i, r) in self.language_rows.iter().enumerate() {
            if r.contains(px, py) { return Some(InstallerHitElement::LanguageRow(i)); }
        }
        for (i, r) in self.disk_cards.iter().enumerate() {
            if r.contains(px, py) { return Some(InstallerHitElement::DiskCard(i)); }
        }
        None
    }
}

// ─── Mac 调色板（对标 macOS 安装助理·与 firstboot_ui 同基调）────────────────

/// 全屏画布底色·Mac 浅灰 rgb(242,242,247)
const BG_CANVAS: Color = Color::from_rgba8(242, 242, 247, 255);
/// 卡片白
const CARD_WHITE: Color = Color::from_rgba8(255, 255, 255, 255);
/// 强调蓝·Mac 系统蓝（当前步圆点 / 主按钮 / 选中态）
const ACCENT_BLUE: Color = Color::from_rgba8(0, 122, 255, 255);
/// 强调绿·Mac 系统绿（已过步圆点 / 完成页绿勾）
const ACCENT_GREEN: Color = Color::from_rgba8(52, 199, 89, 255);
/// 中性灰（未到步圆点）
const NEUTRAL_GRAY: Color = Color::from_rgba8(199, 199, 204, 255);
/// 边框灰（语言行 / 磁盘卡 / 次按钮描边）
const BORDER_GRAY: Color = Color::from_rgba8(209, 209, 214, 255);
/// 控件浅底（未选行 / 摘要卡填充）
const CONTROL_FILL: Color = Color::from_rgba8(247, 247, 250, 255);
/// 副文字 rgb(60,60,67)（磁盘型号行 / 进度百分比 / 完成页副句）
const TEXT_SECONDARY: Color = Color::from_rgba8(60, 60, 67, 255);
/// 错误红·Mac systemRed（验证错误红字 / 警告条竖线）
const ERROR_RED: Color = Color::from_rgba8(255, 59, 48, 255);
/// 警告条底色·systemRed 低透明
const WARN_BG_RED: Color = Color::from_rgba8(255, 59, 48, 26);
/// 警告条文字·深红
const WARN_TEXT_RED: Color = Color::from_rgba8(200, 40, 30, 255);
/// 进度条轨道浅灰 rgb(229,229,234)
const TRACK_GRAY: Color = Color::from_rgba8(229, 229, 234, 255);
/// 磁盘图标占位圆浅灰（与轨道同灰）
const ICON_GRAY: Color = Color::from_rgba8(229, 229, 234, 255);

// ─── hover 态色（Mac：悬停轻微加深·不变形不跳色）───────────────────────────

/// 系统蓝 hover 加深 rgb(0,106,225)
const ACCENT_BLUE_HOVER: Color = Color::from_rgba8(0, 106, 225, 255);
/// 白底次按钮 hover 浅灰 rgb(246,246,248)
const CARD_WHITE_HOVER: Color = Color::from_rgba8(246, 246, 248, 255);
/// 语言行 / 磁盘卡 hover 浅底加深 rgb(238,238,242)
const ROW_FILL_HOVER: Color = Color::from_rgba8(238, 238, 242, 255);

// ─── 启动介质卡降透明变体（同色低 alpha·整卡视觉弱化）──────────────────────

const BORDER_GRAY_DIM: Color = Color::from_rgba8(209, 209, 214, 130);
const CONTROL_FILL_DIM: Color = Color::from_rgba8(247, 247, 250, 130);
const TEXT_PRIMARY_DIM: Color = Color::from_rgba8(29, 29, 31, 140);
const TEXT_SECONDARY_DIM: Color = Color::from_rgba8(60, 60, 67, 130);
const ICON_GRAY_DIM: Color = Color::from_rgba8(229, 229, 234, 130);

// ─── 布局常量（800x600 基准·卡片比例相对 w/h·页内节奏相对 card.y0）─────────

/// 卡片左/右缘比例（x 0.14~0.86）
const CARD_X0: f64 = 0.14;
const CARD_X1: f64 = 0.86;
/// 卡片上/下缘比例（y 0.08~0.92）
const CARD_Y0: f64 = 0.08;
const CARD_Y1: f64 = 0.92;
/// 卡片圆角半径
const CARD_RADIUS: f64 = 18.0;

// 共用页眉
const HEADER_TITLE_TOP: f64 = 28.0;
const STEP_DOTS_Y: f64 = 72.0;
const STEP_DOT_RADIUS: f64 = 4.0;
const STEP_DOT_SPACING: f64 = 24.0;

// Welcome 页纵向节奏
const WELCOME_LOGO_CY: f64 = 148.0;
const WELCOME_LOGO_R: f64 = 36.0;
const WELCOME_TITLE_TOP: f64 = 200.0;
const WELCOME_HINT_TOP: f64 = 242.0;
const WELCOME_LANG_TOP: f64 = 272.0;
const LANG_ROW_H: f64 = 44.0;
const LANG_ROW_GAP: f64 = 10.0;

// DiskSelect / Confirm 共用节标题
const SECTION_TITLE_TOP: f64 = 110.0;
const SECTION_SUB_TOP: f64 = 138.0;

// DiskSelect 页
const DISK_LIST_TOP: f64 = 166.0;
const DISK_CARD_H: f64 = 64.0;
const DISK_CARD_GAP: f64 = 12.0;

// Confirm 页
const SUMMARY_TOP: f64 = 150.0;
const SUMMARY_ROW_H: f64 = 32.0;
const SUMMARY_PAD_Y: f64 = 14.0;
const WARN_BAR_TOP: f64 = 290.0;
const WARN_BAR_H: f64 = 48.0;

// Progress 页
const PROG_TITLE_TOP: f64 = 180.0;
const PROG_BAR_TOP: f64 = 240.0;
const PROG_BAR_H: f64 = 8.0;
const PROG_PCT_TOP: f64 = 264.0;
const PROG_STAGE_TOP: f64 = 290.0;

// 按钮行（Welcome/DiskSelect/Confirm 有·距卡底 64px）
const BTN_BOTTOM_OFFSET: f64 = 64.0;
const BTN_H: f64 = 44.0;
const NEXT_BTN_W: f64 = 140.0;
const PREV_BTN_W: f64 = 100.0;

/// 卡内内容区左缘（左右各留卡宽 10% 呼吸感·学 firstboot_ui CardBounds）
fn content_x0(card: &HitRect) -> f64 {
    card.x0 + (card.x1 - card.x0) * 0.10
}
fn content_x1(card: &HitRect) -> f64 {
    card.x1 - (card.x1 - card.x0) * 0.10
}

// ─── 布局计算（交互元素唯一坐标源）────────────────────────────────────────

/// 计算当前帧的完整布局。
///
/// 这是 draw 和 hit-test 的唯一坐标来源——两者都调用此函数，不各自算一套。
/// 按钮 / 语言行 / 磁盘卡的几何公式只允许出现在本函数里。
pub fn installer_layout(state: &InstallerState, width: u32, height: u32) -> InstallerLayout {
    let w = width as f64;
    let h = height as f64;
    let card = HitRect::new(w * CARD_X0, h * CARD_Y0, w * CARD_X1, h * CARD_Y1);
    let cx = (card.x0 + card.x1) / 2.0;
    let x0 = content_x0(&card);
    let x1 = content_x1(&card);
    let content_w = x1 - x0;

    // ── 按钮矩形（按钮几何唯一公式·主按钮 cx+10 起·次按钮 cx-10-100）
    let btn_y = card.y1 - BTN_BOTTOM_OFFSET;
    let next_rect = HitRect::new(cx + 10.0, btn_y, cx + 10.0 + NEXT_BTN_W, btn_y + BTN_H);
    let prev_rect = HitRect::new(cx - 10.0 - PREV_BTN_W, btn_y, cx - 10.0, btn_y + BTN_H);

    let mut language_rows = Vec::new();
    let mut disk_cards = Vec::new();

    // ── hit 列表按 step 门控
    let (next_button, prev_button) = match state.step {
        InstallerStep::Welcome => {
            // 语言行：每行宽 content 60% 居中·高 44·行间距 10
            let lang_w = content_w * 0.60;
            let lang_x0 = cx - lang_w / 2.0;
            let rows_top = card.y0 + WELCOME_LANG_TOP;
            for i in 0..state.languages.len() {
                let y0 = rows_top + (LANG_ROW_H + LANG_ROW_GAP) * i as f64;
                language_rows.push(HitRect::new(lang_x0, y0, lang_x0 + lang_w, y0 + LANG_ROW_H));
            }
            (Some(next_rect), None)
        }
        InstallerStep::DiskSelect => {
            // 磁盘卡：content 全宽·高 64·间距 12
            let list_top = card.y0 + DISK_LIST_TOP;
            for i in 0..state.disks.len() {
                let y0 = list_top + (DISK_CARD_H + DISK_CARD_GAP) * i as f64;
                disk_cards.push(HitRect::new(x0, y0, x1, y0 + DISK_CARD_H));
            }
            (Some(next_rect), Some(prev_rect))
        }
        InstallerStep::Confirm => (Some(next_rect), Some(prev_rect)),
        // 安装中不可取消（v1）·完成页自动重启：均无按钮
        InstallerStep::Progress | InstallerStep::Complete => (None, None),
    };

    InstallerLayout { card, next_button, prev_button, language_rows, disk_cards }
}

// ─── 公共入口 ─────────────────────────────────────────────────────────────

/// 根据 `InstallerState` 构建 vello 安装引导场景。
///
/// 调用方按帧调用，传入当前状态即可；场景完整重建（无增量）。
///
/// # 参数
/// - `state`：当前安装引导状态
/// - `width` / `height`：渲染目标分辨率（像素）
/// - `text`：TextRenderer 引用（每帧复用·不重建 FontSystem）
/// - `hovered`：当前悬停元素（无悬停传 None）
pub fn build_installer_scene(
    state: &InstallerState,
    width: u32,
    height: u32,
    text: &mut TextRenderer,
    hovered: Option<&InstallerHitElement>,
) -> Scene {
    let layout = installer_layout(state, width, height);
    let mut scene = Scene::new();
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

    // 2. 居中白色圆角大卡片（软阴影·学 firstboot_ui 卡片画法）
    draw_card(&mut scene, &layout.card);

    let locale = state.locale;

    // 3. 五页共用页眉（标题 + 5 步圆点指示器）
    draw_header(&mut scene, &layout.card, state.step, text, locale);

    // 4. 当前步骤页体
    match state.step {
        InstallerStep::Welcome => draw_step_welcome(&mut scene, &layout, state, text, hovered),
        InstallerStep::DiskSelect => {
            draw_step_disk_select(&mut scene, &layout, state, text, hovered)
        }
        InstallerStep::Confirm => draw_step_confirm(&mut scene, &layout, state, text),
        InstallerStep::Progress => draw_step_progress(&mut scene, &layout, state, text),
        InstallerStep::Complete => draw_step_complete(&mut scene, &layout, text, locale),
    }

    // 5. 按钮行（可见性由 layout 按步骤决定·Confirm 步主按钮文案改「开始安装」）
    if let Some(rect) = &layout.next_button {
        let label = if state.step == InstallerStep::Confirm {
            t(MsgKey::InstallerBtnStartInstall, locale)
        } else {
            t(MsgKey::InstallerBtnContinue, locale)
        };
        draw_next_button(
            &mut scene, rect, label, text,
            matches!(hovered, Some(InstallerHitElement::NextButton)),
        );
    }
    if let Some(rect) = &layout.prev_button {
        draw_prev_button(
            &mut scene, rect, text,
            matches!(hovered, Some(InstallerHitElement::PrevButton)),
            locale,
        );
    }

    // 6. T6 键盘焦点环（当前焦点元素外缘·Mac 风蓝色）。
    if let Some(focus) = state.focus {
        if let Some((rect, radius)) = installer_focus_rect(focus, &layout) {
            draw_focus_ring(&mut scene, &rect, radius);
        }
    }

    scene
}

/// 把安装器焦点元素映射到 layout 矩形 + 焦点环圆角（焦点环绘制用）。
fn installer_focus_rect(focus: InstallerFocus, layout: &InstallerLayout) -> Option<(HitRect, f64)> {
    match focus {
        // 语言行圆角 10 / 磁盘卡 12 / 按钮 10
        InstallerFocus::LanguageRow(i) => layout.language_rows.get(i).map(|r| (*r, 10.0)),
        InstallerFocus::DiskCard(i) => layout.disk_cards.get(i).map(|r| (*r, 12.0)),
        InstallerFocus::PrevButton => layout.prev_button.map(|r| (r, 10.0)),
        InstallerFocus::NextButton => layout.next_button.map(|r| (r, 10.0)),
    }
}

// ─── 卡片 + 页眉 ──────────────────────────────────────────────────────────

/// 居中白卡（Mac 真高斯软阴影 + 发丝线边框·浮层档·替掉旧叠层假阴影的台阶感）
fn draw_card(scene: &mut Scene, card: &HitRect) {
    style::draw_card(
        scene,
        &Rect::new(card.x0, card.y0, card.x1, card.y1),
        CARD_RADIUS,
        style::Elevation::Floating,
    );
}

/// 五页共用页眉：标题「AgentX OS 安装程序」+ 5 步小圆点指示器（无文字标签）
fn draw_header(scene: &mut Scene, card: &HitRect, step: InstallerStep, text: &mut TextRenderer, locale: Locale) {
    let cx = (card.x0 + card.x1) / 2.0;
    text.draw_text_centered_w(
        scene, t(MsgKey::InstallerHeaderTitle, locale),
        cx, card.y0 + HEADER_TITLE_TOP, 20.0, TEXT_PRIMARY, FontWeight::Semibold,
    );

    // 5 步圆点（当前蓝 / 已过绿 / 未到灰·间距 24px 整组居中）
    let cur = step_index(step);
    let dots_y = card.y0 + STEP_DOTS_Y;
    for i in 0..5usize {
        let x = cx + (i as f64 - 2.0) * STEP_DOT_SPACING;
        let color = if i == cur {
            ACCENT_BLUE
        } else if i < cur {
            ACCENT_GREEN
        } else {
            NEUTRAL_GRAY
        };
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            color,
            None,
            &Circle::new((x, dots_y), STEP_DOT_RADIUS),
        );
    }
}

/// 返回当前步骤的数字索引（0..=4·圆点指示器用）
fn step_index(step: InstallerStep) -> usize {
    match step {
        InstallerStep::Welcome => 0,
        InstallerStep::DiskSelect => 1,
        InstallerStep::Confirm => 2,
        InstallerStep::Progress => 3,
        InstallerStep::Complete => 4,
    }
}

// ─── 页 1：Welcome ────────────────────────────────────────────────────────

fn draw_step_welcome(
    scene: &mut Scene,
    layout: &InstallerLayout,
    state: &InstallerState,
    text: &mut TextRenderer,
    hovered: Option<&InstallerHitElement>,
) {
    let card = &layout.card;
    let cx = (card.x0 + card.x1) / 2.0;

    // 中央大圆 logo 占位（系统蓝圆 + 白字「AX」盒内居中）
    let logo_cy = card.y0 + WELCOME_LOGO_CY;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ACCENT_BLUE,
        None,
        &Circle::new((cx, logo_cy), WELCOME_LOGO_R),
    );
    text.draw_text_in_box_w(
        scene, "AX",
        cx - WELCOME_LOGO_R, logo_cy - WELCOME_LOGO_R,
        cx + WELCOME_LOGO_R, logo_cy + WELCOME_LOGO_R,
        20.0, TEXT_WHITE, HAlign::Center, FontWeight::Semibold,
    );

    // 欢迎标题 + 语言提示（真实测宽居中）
    text.draw_text_centered_w(
        scene, t(MsgKey::InstallerWelcomeTitle, state.locale),
        cx, card.y0 + WELCOME_TITLE_TOP, 24.0, TEXT_PRIMARY, FontWeight::Semibold,
    );
    text.draw_text_centered(
        scene, t(MsgKey::InstallerWelcomeChooseLang, state.locale),
        cx, card.y0 + WELCOME_HINT_TOP, 13.0, TEXT_MUTED,
    );

    // 语言列表（矩形来自 layout·选中=蓝底白字 Semibold·未选=浅底灰描边深字）
    for (i, rect) in layout.language_rows.iter().enumerate() {
        let selected = i == state.selected_language;
        let is_hov = matches!(hovered, Some(InstallerHitElement::LanguageRow(j)) if *j == i);
        let label = state.languages.get(i).map(|s| s.as_str()).unwrap_or("");
        draw_language_row(scene, rect, label, selected, is_hov, text);
    }
}

/// 语言行（选中 = 系统蓝填充白字·未选 = 浅底灰描边近黑字·hover 轻微加深）
fn draw_language_row(
    scene: &mut Scene,
    rect: &HitRect,
    label: &str,
    selected: bool,
    hovered: bool,
    text: &mut TextRenderer,
) {
    if selected {
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            if hovered { ACCENT_BLUE_HOVER } else { ACCENT_BLUE },
            None,
            &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
        );
        text.draw_text_in_box_w(
            scene, label, rect.x0, rect.y0, rect.x1, rect.y1,
            14.0, TEXT_WHITE, HAlign::Center, FontWeight::Semibold,
        );
    } else {
        // 未选行：浅底填充 + 真 1px 发丝线描边（hover 浅底加深·替掉伪边框）
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            if hovered { ROW_FILL_HOVER } else { CONTROL_FILL },
            None,
            &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
        );
        style::draw_hairline_border(
            scene,
            &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1),
            10.0,
            BORDER_GRAY,
        );
        text.draw_text_in_box(
            scene, label, rect.x0, rect.y0, rect.x1, rect.y1,
            14.0, TEXT_PRIMARY, HAlign::Center,
        );
    }
}

// ─── 页 2：DiskSelect ─────────────────────────────────────────────────────

fn draw_step_disk_select(
    scene: &mut Scene,
    layout: &InstallerLayout,
    state: &InstallerState,
    text: &mut TextRenderer,
    hovered: Option<&InstallerHitElement>,
) {
    let card = &layout.card;
    let x0 = content_x0(card);

    // 节标题 + 抹盘警示副句
    text.draw_text_w(
        scene, t(MsgKey::InstallerDiskSelectTitle, state.locale),
        x0, card.y0 + SECTION_TITLE_TOP, 18.0, TEXT_PRIMARY, FontWeight::Semibold,
    );
    // TODO(i18n 增量): 抹盘警示副句暂留中文写死，后续按 key 迁入 i18n 表
    text.draw_text(
        scene, "安装将抹掉所选磁盘上的全部数据",
        x0, card.y0 + SECTION_SUB_TOP, 12.0, TEXT_MUTED,
    );

    // 磁盘卡列表（矩形来自 layout）
    for (i, rect) in layout.disk_cards.iter().enumerate() {
        let Some(disk) = state.disks.get(i) else { continue };
        let selected = state.selected_disk == Some(i);
        let is_hov = matches!(hovered, Some(InstallerHitElement::DiskCard(j)) if *j == i);
        draw_disk_card(scene, rect, disk, selected, is_hov, text);
    }

    // 验证错误红字（列表下方·Mac systemRed）
    if let Some(err) = &state.validation_error {
        let list_bottom = layout
            .disk_cards
            .last()
            .map(|r| r.y1)
            .unwrap_or(card.y0 + DISK_LIST_TOP);
        text.draw_text(scene, err, x0, list_bottom + 14.0, 12.0, ERROR_RED);
    }
}

/// 磁盘卡（选中 = 蓝 2px 描边·未选 = 灰描边浅底·启动介质整卡降透明 + 右侧标签）
fn draw_disk_card(
    scene: &mut Scene,
    rect: &HitRect,
    disk: &DiskInfo,
    selected: bool,
    hovered: bool,
    text: &mut TextRenderer,
) {
    // 启动介质整卡降透明（用低 alpha 变体色·不可装目标的视觉弱化）
    let dim = disk.is_live_medium;

    if selected {
        // 蓝 2px 描边：外蓝框 + 内缩 2 白底（选中卡不会是启动介质·SelectDisk 已拒选）
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            ACCENT_BLUE,
            None,
            &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 12.0),
        );
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            CARD_WHITE,
            None,
            &RoundedRect::new(rect.x0 + 2.0, rect.y0 + 2.0, rect.x1 - 2.0, rect.y1 - 2.0, 10.0),
        );
    } else {
        // 浅底填充 + 真 1px 发丝线描边（hover 浅底加深·启动介质不响应 hover 加深·替掉伪边框）
        let fill = if dim {
            CONTROL_FILL_DIM
        } else if hovered {
            ROW_FILL_HOVER
        } else {
            CONTROL_FILL
        };
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            fill,
            None,
            &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 12.0),
        );
        style::draw_hairline_border(
            scene,
            &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1),
            12.0,
            if dim { BORDER_GRAY_DIM } else { BORDER_GRAY },
        );
    }

    // 左侧磁盘图标占位圆（28px 直径浅灰·垂直居中）
    let mid_y = (rect.y0 + rect.y1) / 2.0;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        if dim { ICON_GRAY_DIM } else { ICON_GRAY },
        None,
        &Circle::new((rect.x0 + 32.0, mid_y), 14.0),
    );

    // 名称（15px Semibold 近黑）+ 下行「{model} · {size_gb} GB」（12px 副文字）
    let tx = rect.x0 + 60.0;
    text.draw_text_w(
        scene, &disk.name,
        tx, rect.y0 + 12.0, 15.0,
        if dim { TEXT_PRIMARY_DIM } else { TEXT_PRIMARY },
        FontWeight::Semibold,
    );
    let sub = format!("{} · {} GB", disk.model, disk.size_gb);
    text.draw_text(
        scene, &sub,
        tx, rect.y0 + 35.0, 12.0,
        if dim { TEXT_SECONDARY_DIM } else { TEXT_SECONDARY },
    );

    // 启动介质标签（右侧·11px 弱灰·真实测宽右对齐·垂直居中）
    if disk.is_live_medium {
        let m = text.measure_w("启动介质", 11.0, FontWeight::Regular);
        text.draw_text(
            scene, "启动介质",
            rect.x1 - 16.0 - m.width, mid_y - m.line_height / 2.0, 11.0, TEXT_MUTED,
        );
    }
}

// ─── 页 3：Confirm ────────────────────────────────────────────────────────

fn draw_step_confirm(
    scene: &mut Scene,
    layout: &InstallerLayout,
    state: &InstallerState,
    text: &mut TextRenderer,
) {
    let card = &layout.card;
    let x0 = content_x0(card);
    let x1 = content_x1(card);

    // 节标题
    text.draw_text_w(
        scene, t(MsgKey::InstallerConfirmTitle, state.locale),
        x0, card.y0 + SECTION_TITLE_TOP, 18.0, TEXT_PRIMARY, FontWeight::Semibold,
    );

    // 摘要卡（浅底圆角·三行 key-value：key 弱文字左对齐·value 近黑真实测宽右对齐）
    let top = card.y0 + SUMMARY_TOP;
    let summary_h = SUMMARY_ROW_H * 3.0 + SUMMARY_PAD_Y * 2.0;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        CONTROL_FILL,
        None,
        &RoundedRect::new(x0, top, x1, top + summary_h, 12.0),
    );
    style::draw_hairline_border(
        scene,
        &Rect::new(x0, top, x1, top + summary_h),
        12.0,
        BORDER_GRAY,
    );

    let disk_value = state
        .selected_disk
        .and_then(|i| state.disks.get(i))
        .map(|d| format!("{}（{} GB）", d.name, d.size_gb))
        .unwrap_or_else(|| "—".to_string());
    let lang_value = state
        .languages
        .get(state.selected_language)
        .cloned()
        .unwrap_or_default();
    // TODO(i18n 增量): 摘要行 key 文案暂留中文写死，后续按 key 迁入 i18n 表
    let rows: [(&str, String); 3] = [
        ("目标磁盘", disk_value),
        ("将安装", "AgentX OS".to_string()),
        ("语言", lang_value),
    ];
    for (i, (key, value)) in rows.iter().enumerate() {
        let row_y0 = top + SUMMARY_PAD_Y + SUMMARY_ROW_H * i as f64;
        let row_y1 = row_y0 + SUMMARY_ROW_H;
        // key（12px 弱文字·行内垂直居中·左留 18px）
        text.draw_text_in_box(
            scene, key, x0 + 18.0, row_y0, x1 - 18.0, row_y1,
            12.0, TEXT_MUTED, HAlign::Left(0.0),
        );
        // value（14px 近黑·真实测宽右对齐·行内垂直居中）
        let m = text.measure_w(value, 14.0, FontWeight::Regular);
        text.draw_text(
            scene, value,
            x1 - 18.0 - m.width, row_y0 + (SUMMARY_ROW_H - m.line_height) / 2.0,
            14.0, TEXT_PRIMARY,
        );
    }

    // 警告条（学 firstboot_ui 信息条画法但用红系：浅红底 + 左竖线 systemRed + 深红文字）
    let wtop = card.y0 + WARN_BAR_TOP;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        WARN_BG_RED,
        None,
        &RoundedRect::new(x0, wtop, x1, wtop + WARN_BAR_H, 8.0),
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ERROR_RED,
        None,
        &Rect::new(x0, wtop + 8.0, x0 + 4.0, wtop + WARN_BAR_H - 8.0),
    );
    // TODO(i18n 增量): 警告条文案暂留中文写死，后续按 key 迁入 i18n 表
    text.draw_text_in_box(
        scene, "此操作不可撤销：目标磁盘将被抹掉",
        x0, wtop, x1, wtop + WARN_BAR_H, 13.0, WARN_TEXT_RED, HAlign::Left(14.0),
    );
}

// ─── 页 4：Progress ───────────────────────────────────────────────────────

fn draw_step_progress(
    scene: &mut Scene,
    layout: &InstallerLayout,
    state: &InstallerState,
    text: &mut TextRenderer,
) {
    let card = &layout.card;
    let cx = (card.x0 + card.x1) / 2.0;
    let content_w = content_x1(card) - content_x0(card);

    // 安装中标题
    text.draw_text_centered_w(
        scene, t(MsgKey::InstallerProgressTitle, state.locale),
        cx, card.y0 + PROG_TITLE_TOP, 18.0, TEXT_PRIMARY, FontWeight::Semibold,
    );

    // 进度条（content 80% 宽居中·轨道浅灰 + 已完成段系统蓝·宽度=percent%）
    let bar_w = content_w * 0.80;
    let bx0 = cx - bar_w / 2.0;
    let by0 = card.y0 + PROG_BAR_TOP;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        TRACK_GRAY,
        None,
        &RoundedRect::new(bx0, by0, bx0 + bar_w, by0 + PROG_BAR_H, 4.0),
    );
    let frac = (state.progress_percent.clamp(0.0, 100.0) / 100.0) as f64;
    if frac > 0.0 {
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            ACCENT_BLUE,
            None,
            &RoundedRect::new(bx0, by0, bx0 + bar_w * frac, by0 + PROG_BAR_H, 4.0),
        );
    }

    // 百分比整数 + 阶段描述（真实测宽居中）
    let pct = format!("{}%", state.progress_percent.round() as i64);
    text.draw_text_centered(scene, &pct, cx, card.y0 + PROG_PCT_TOP, 13.0, TEXT_SECONDARY);
    text.draw_text_centered(
        scene, &state.progress_stage,
        cx, card.y0 + PROG_STAGE_TOP, 13.0, TEXT_MUTED,
    );
}

// ─── 页 5：Complete ───────────────────────────────────────────────────────

fn draw_step_complete(scene: &mut Scene, layout: &InstallerLayout, text: &mut TextRenderer, locale: Locale) {
    let card = &layout.card;
    let cx = (card.x0 + card.x1) / 2.0;
    let card_h = card.y1 - card.y0;

    // 绿勾大圆（学 firstboot_ui draw_step_done：系统绿圆 + 白勾盒内居中）
    let check_cy = card.y0 + card_h * 0.38;
    let check_r = 40.0;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ACCENT_GREEN,
        None,
        &Circle::new((cx, check_cy), check_r),
    );
    text.draw_text_in_box(
        scene, "✓",
        cx - check_r, check_cy - check_r, cx + check_r, check_cy + check_r,
        36.0, TEXT_WHITE, HAlign::Center,
    );

    // 完成文案 + 重启提示（真实测宽居中）
    text.draw_text_centered_w(
        scene, t(MsgKey::InstallerCompleteTitle, locale),
        cx, check_cy + check_r + 28.0, 24.0, TEXT_PRIMARY, FontWeight::Semibold,
    );
    // TODO(i18n 增量): 重启提示文案暂留中文写死，后续按 key 迁入 i18n 表
    text.draw_text_centered(
        scene, "即将重启并进入首次配置…",
        cx, check_cy + check_r + 72.0, 14.0, TEXT_SECONDARY,
    );
}

// ─── 按钮 ─────────────────────────────────────────────────────────────────

/// 「继续 / 开始安装」主按钮（系统蓝填充·白字·矩形来自 layout·hover 加深）
fn draw_next_button(
    scene: &mut Scene,
    rect: &HitRect,
    label: &str,
    text: &mut TextRenderer,
    hovered: bool,
) {
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        if hovered { ACCENT_BLUE_HOVER } else { ACCENT_BLUE },
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
    );
    text.draw_text_in_box_w(
        scene, label, rect.x0, rect.y0, rect.x1, rect.y1,
        15.0, TEXT_WHITE, HAlign::Center, FontWeight::Semibold,
    );
}

/// 「返回」次按钮（Mac 次按钮·白底 + 灰描边 + 近黑文字·hover 浅灰底）
fn draw_prev_button(scene: &mut Scene, rect: &HitRect, text: &mut TextRenderer, hovered: bool, locale: Locale) {
    // Mac 次按钮：白底填充 + 真 1px 发丝线描边（替掉「外框填充 + 内缩白底」伪边框）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        if hovered { CARD_WHITE_HOVER } else { CARD_WHITE },
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
    );
    style::draw_hairline_border(
        scene,
        &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1),
        10.0,
        BORDER_GRAY,
    );
    text.draw_text_in_box_w(
        scene, t(MsgKey::InstallerBtnBack, locale), rect.x0, rect.y0, rect.x1, rect.y1,
        14.0, TEXT_PRIMARY, HAlign::Center, FontWeight::Semibold,
    );
}

// ─── 测试（纯几何·不渲染）─────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::installer::DiskInfo;

    /// 测试用三块盘（index 2 = 启动介质）
    fn demo_disks() -> Vec<DiskInfo> {
        vec![
            DiskInfo {
                name: "NVMe 系统盘".into(),
                model: "Samsung 980 PRO".into(),
                size_gb: 512,
                is_live_medium: false,
            },
            DiskInfo {
                name: "SATA SSD".into(),
                model: "Crucial MX500".into(),
                size_gb: 1024,
                is_live_medium: false,
            },
            DiskInfo {
                name: "U盘".into(),
                model: "SanDisk Ultra".into(),
                size_gb: 32,
                is_live_medium: true,
            },
        ]
    }

    /// 布局按 step 门控：Welcome 才有语言行（无 prev）、DiskSelect 才有磁盘卡、
    /// Progress/Complete 无任何按钮与行
    #[test]
    fn layout_gates_hit_elements_by_step() {
        let mut state = InstallerState::new(demo_disks());

        // Welcome：语言行 2（与 languages 等长）·有继续无返回·无磁盘卡
        let l = installer_layout(&state, 800, 600);
        assert_eq!(l.language_rows.len(), 2);
        assert!(l.next_button.is_some());
        assert!(l.prev_button.is_none(), "Welcome 无返回按钮");
        assert!(l.disk_cards.is_empty());

        // DiskSelect：磁盘卡 3（与 disks 等长）·继续+返回都有·无语言行
        state.step = InstallerStep::DiskSelect;
        let l = installer_layout(&state, 800, 600);
        assert_eq!(l.disk_cards.len(), 3);
        assert!(l.next_button.is_some() && l.prev_button.is_some());
        assert!(l.language_rows.is_empty());

        // Confirm：两按钮都有·无行无卡
        state.step = InstallerStep::Confirm;
        let l = installer_layout(&state, 800, 600);
        assert!(l.next_button.is_some() && l.prev_button.is_some());
        assert!(l.language_rows.is_empty() && l.disk_cards.is_empty());

        // Progress / Complete：无任何按钮与行
        for step in [InstallerStep::Progress, InstallerStep::Complete] {
            state.step = step;
            let l = installer_layout(&state, 800, 600);
            assert!(l.next_button.is_none() && l.prev_button.is_none());
            assert!(l.language_rows.is_empty() && l.disk_cards.is_empty());
        }
    }

    /// 命中测试：按钮/语言行/磁盘卡中心点各自命中·卡外空白不命中
    #[test]
    fn hit_test_resolves_buttons_rows_cards() {
        let mut state = InstallerState::new(demo_disks());

        // Welcome：继续按钮中心 / 语言行中心 / 卡外空白
        let l = installer_layout(&state, 800, 600);
        let nb = l.next_button.unwrap();
        assert_eq!(
            l.hit_test((nb.x0 + nb.x1) / 2.0, (nb.y0 + nb.y1) / 2.0),
            Some(InstallerHitElement::NextButton),
        );
        let row1 = l.language_rows[1];
        assert_eq!(
            l.hit_test((row1.x0 + row1.x1) / 2.0, (row1.y0 + row1.y1) / 2.0),
            Some(InstallerHitElement::LanguageRow(1)),
        );
        assert_eq!(l.hit_test(5.0, 5.0), None, "卡外空白不命中");

        // DiskSelect：磁盘卡中心 / 返回按钮中心
        state.step = InstallerStep::DiskSelect;
        let l = installer_layout(&state, 800, 600);
        let c2 = l.disk_cards[2];
        assert_eq!(
            l.hit_test((c2.x0 + c2.x1) / 2.0, (c2.y0 + c2.y1) / 2.0),
            Some(InstallerHitElement::DiskCard(2)),
        );
        let pb = l.prev_button.unwrap();
        assert_eq!(
            l.hit_test((pb.x0 + pb.x1) / 2.0, (pb.y0 + pb.y1) / 2.0),
            Some(InstallerHitElement::PrevButton),
        );
    }
}
