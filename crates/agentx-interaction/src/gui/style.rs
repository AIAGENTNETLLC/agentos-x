//! 共享视觉样式层（Mac 系统级质感统一·Linux-only）
//!
//! T7 视觉精修：把四个 *_ui.rs（firstboot/installer/conversation/dashboard）
//! 各自手写的卡片底色 + 叠层假阴影 + 粗边框收敛到一处，统一为：
//!   - 真高斯软阴影（vello draw_blurred_rounded_rect·消除叠层台阶感）
//!   - 发丝线边框（1px 内缩描边·不再用「大圆角矩形垫底 +1px 内缩白卡」伪边框）
//!   - 贴 macOS 系统调色板（BG_CANVAS 242,242,247 / 系统蓝 0,122,255 /
//!     系统绿 52,199,89 / 中性灰阶）
//!   - 可选毛玻璃浮层（半透明白 + 模糊背景·用于 dashboard 卡 / 底部审批浮层）
//!
//! 铁律：只提质感，不动布局几何（卡片矩形、命中坐标由各 *_ui.rs 的 layout 决定，
//! 本模块只负责「在给定矩形里画得更像 Mac」）。

use vello::{
    kurbo::{Affine, Rect, RoundedRect, Stroke},
    peniko::{Color, Fill},
    Scene,
};

// ─── macOS 系统调色板（单一事实源·各 *_ui.rs 复用）──────────────────────────

/// 桌面/页面画布底色（macOS Sonoma 浅灰 systemGroupedBackground）。
pub const BG_CANVAS: Color = Color::from_rgba8(242, 242, 247, 255);
/// 纯白卡片/栏底。
pub const SURFACE_WHITE: Color = Color::from_rgba8(255, 255, 255, 255);
/// 二级填充（控件底/输入框底·极浅灰·secondarySystemFill 观感）。
pub const SURFACE_SUBTLE: Color = Color::from_rgba8(247, 247, 250, 255);

/// 系统蓝（systemBlue·主行动/焦点）。
pub const SYSTEM_BLUE: Color = Color::from_rgba8(0, 122, 255, 255);
/// 系统绿（systemGreen·成功/在线）。
pub const SYSTEM_GREEN: Color = Color::from_rgba8(52, 199, 89, 255);
/// 系统橙（systemOrange·警告）。
pub const SYSTEM_ORANGE: Color = Color::from_rgba8(255, 149, 0, 255);
/// 系统红（systemRed·危险/错误）。
pub const SYSTEM_RED: Color = Color::from_rgba8(255, 59, 48, 255);

/// 发丝线分隔/边框灰（separator·1px 用·非常淡）。
pub const HAIRLINE: Color = Color::from_rgba8(216, 216, 220, 255);
/// 更淡的分隔线（栏内分割·opaqueSeparator 偏淡）。
pub const DIVIDER: Color = Color::from_rgba8(229, 229, 234, 255);

// ─── 软阴影（真高斯·消除叠层台阶感）────────────────────────────────────────

/// 阴影强度档位（不同层级元素用不同柔度/浓度，营造 Mac 卡片层次）。
#[derive(Debug, Clone, Copy)]
pub enum Elevation {
    /// 底卡（贴在画布上的内容卡·轻微浮起·dashboard 资源卡等）。
    Card,
    /// 浮层（对话框/居中主卡/底部审批浮层·明显浮起）。
    Floating,
}

impl Elevation {
    /// (向下偏移 dy, 高斯标准差 std_dev, 阴影黑色 alpha)
    fn params(self) -> (f64, f64, u8) {
        match self {
            // 轻浮起：偏移小、柔度中、很淡——Mac 内容卡的「几乎贴地」感。
            Elevation::Card => (3.0, 8.0, 28),
            // 明显浮起：偏移大、柔度高、稍浓——Mac 浮层/对话框的「悬空」感。
            Elevation::Floating => (6.0, 16.0, 55),
        }
    }
}

/// 在 `rect`（圆角 `radius`）下方画一层 Mac 风真高斯软阴影。
///
/// 用 vello `draw_blurred_rounded_rect`（GPU/CPU 真高斯模糊）替代旧的
/// 「2~3 层偏移半透明黑矩形」假阴影——后者在高 DPI 下有可见的台阶/硬边。
pub fn draw_soft_shadow(scene: &mut Scene, rect: &Rect, radius: f64, elevation: Elevation) {
    let (dy, std_dev, alpha) = elevation.params();
    scene.draw_blurred_rounded_rect(
        Affine::IDENTITY,
        Rect::new(rect.x0, rect.y0 + dy, rect.x1, rect.y1 + dy),
        Color::from_rgba8(0, 0, 0, alpha),
        radius,
        std_dev,
    );
}

// ─── 发丝线边框（1px 内缩·不再用伪边框）──────────────────────────────────

/// 在 `rect`（圆角 `radius`）内缘画一条 1px 发丝线边框（Mac hairline）。
///
/// 用真 `stroke(width=1.0)` 内缩半像素描边，替代旧的「先填一个大圆角矩形当边框、
/// 再填一个 +1px 内缩的白卡盖住中间」——后者会让边框看起来偏粗且圆角不齐。
pub fn draw_hairline_border(scene: &mut Scene, rect: &Rect, radius: f64, color: Color) {
    // 内缩 0.5px 让 1px 描边落在卡片边界内侧，边缘干净不外溢。
    let inset = RoundedRect::new(
        rect.x0 + 0.5,
        rect.y0 + 0.5,
        rect.x1 - 0.5,
        rect.y1 - 0.5,
        (radius - 0.5).max(0.0),
    );
    scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, color, None, &inset);
}

// ─── 标准卡片（软阴影 + 白底 + 发丝线边框 一站式）──────────────────────────

/// 画一张 Mac 风标准卡片：底部真高斯软阴影 + 白色圆角主体 + 1px 发丝线边框。
///
/// 各 *_ui.rs 的卡片绘制收敛到这一个调用，保证四界面卡片层次/边框/阴影完全统一。
///
/// # 参数
/// - `rect`：卡片几何（由调用方 layout 决定·本函数不改坐标）
/// - `radius`：圆角
/// - `elevation`：浮起档位（底卡 / 浮层）
pub fn draw_card(scene: &mut Scene, rect: &Rect, radius: f64, elevation: Elevation) {
    draw_card_filled(scene, rect, radius, elevation, SURFACE_WHITE);
}

/// 同 `draw_card`，但允许指定卡片主体填充色（如毛玻璃浮层的半透明白）。
pub fn draw_card_filled(
    scene: &mut Scene,
    rect: &Rect,
    radius: f64,
    elevation: Elevation,
    fill: Color,
) {
    draw_soft_shadow(scene, rect, radius, elevation);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        fill,
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, radius),
    );
    draw_hairline_border(scene, rect, radius, HAIRLINE);
}

// ─── 毛玻璃浮层（半透明白·用于浮层/dashboard 卡的轻盈感）────────────────────

/// 毛玻璃浮层底色（高透白·叠在内容上时透出底层颜色·近似 macOS materials）。
pub const GLASS_WHITE: Color = Color::from_rgba8(255, 255, 255, 220);

/// 画一张毛玻璃风浮层卡：软阴影 + 半透明白主体 + 发丝线边框 + 顶部高光线。
///
/// vello 0.9 无原生 backdrop-blur，这里用「高透白 + 顶部 1px 内高光」近似 Mac
/// 玻璃材质的轻盈层次（真 backdrop 模糊待 vello 支持后再升级）。
/// 用于 dashboard 卡 / 底部审批浮层等需要「浮在内容上但仍透气」的层。
pub fn draw_glass_panel(scene: &mut Scene, rect: &Rect, radius: f64) {
    draw_soft_shadow(scene, rect, radius, Elevation::Floating);
    // 半透明白主体（透出底层 → 玻璃感）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        GLASS_WHITE,
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, radius),
    );
    // 顶部内高光（1px 近白·营造玻璃上沿反光）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 255, 255, 235),
        None,
        &Rect::new(rect.x0 + radius, rect.y0 + 1.0, rect.x1 - radius, rect.y0 + 2.0),
    );
    draw_hairline_border(scene, rect, radius, HAIRLINE);
}
