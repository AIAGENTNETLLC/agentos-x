//! 窗口合成器（compositor·把 Workspace 的多个窗口按 z 序合成到一帧·Linux-only 渲染）
//!
//! 这是「完整图形操作系统」桌面版的合成脊柱：window.rs 提供纯数据模型
//! （窗口集合 / z 序 / 焦点 / 拖动 / 平铺几何·跨平台零图形依赖），本模块在其上
//! 加「装饰 + 命中分发 + 合成绘制」——把若干逻辑窗口画成 macOS 质感的浮动窗口
//! （圆角 + 软阴影 + 标题栏 + 红绿灯交通灯按钮），再用一个 vello::Scene 一次回读上屏。
//!
//! 设计纪律（学 window.rs / style.rs）：
//!   - 几何/装饰常量集中在 `Deco`，命中区域用同一套常量推导（画与命中同口径·不漂移）。
//!   - 内容区先用每窗一块占位卡（标题 + 种类说明），不改既有四个全屏 *_ui builder——
//!     MVP 先把「多窗口合成 + 装饰 + 焦点/拖动/关闭」跑通；把真实页塞进内容区是下一步
//!     （内容区给的是子矩形·后续可让 *_ui builder 渲到子区或离屏纹理再贴）。
//!   - 纯绘制 + 纯命中：与 DRM / 输入循环的接线在 shell.rs（宇上真渲真验）。
//!
//! 坐标系：逻辑像素，与 window.rs::Rect / vello kurbo 同口径。

use vello::{
    kurbo::{Affine, Circle, Point, Rect as KRect, RoundedRect},
    peniko::{Color, Fill},
    Scene,
};

use super::style::{self, Elevation};
use super::text::{FontWeight, TextRenderer};
use super::window::{Rect, Window, WindowId, WindowKind, Workspace};

// ─── 装饰几何常量（画与命中同口径·单一事实源）──────────────────────────────

/// 窗口装饰几何（标题栏 / 圆角 / 交通灯按钮·全逻辑像素）。
pub struct Deco;

impl Deco {
    /// 标题栏高度。
    pub const TITLEBAR_H: f64 = 38.0;
    /// 窗口圆角半径（macOS 窗口大圆角）。
    pub const RADIUS: f64 = 12.0;
    /// 交通灯按钮半径。
    pub const LIGHT_R: f64 = 6.5;
    /// 第一颗交通灯圆心距窗口左缘。
    pub const LIGHT_X0: f64 = 20.0;
    /// 交通灯之间圆心间距。
    pub const LIGHT_GAP: f64 = 20.0;
}

// ─── 命中结果（输入分发用）──────────────────────────────────────────────────

/// 一次指针按下命中到窗口的哪个部位（shell 输入循环据此决定动作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowHit {
    /// 命中关闭按钮（红灯）→ 关窗。
    Close(WindowId),
    /// 命中最小化按钮（黄灯）→ 最小化。
    Minimize(WindowId),
    /// 命中最大化按钮（绿灯）→ 最大化/还原（MVP 先记录·切平铺留后续）。
    Zoom(WindowId),
    /// 命中标题栏空白处 → 开始拖动（同时获焦）。
    Titlebar(WindowId),
    /// 命中内容区 → 获焦（事件后续转交该窗内容的命中分发）。
    Content(WindowId),
}

impl WindowHit {
    /// 取该命中所属窗口 id（统一「点哪个窗都先获焦」用）。
    pub fn window(self) -> WindowId {
        match self {
            WindowHit::Close(id)
            | WindowHit::Minimize(id)
            | WindowHit::Zoom(id)
            | WindowHit::Titlebar(id)
            | WindowHit::Content(id) => id,
        }
    }
}

// ─── 合成器（Workspace + 拖动交互态）────────────────────────────────────────

/// 桌面合成器：持工作区 + 当前拖动态。
///
/// shell.rs 持有一个 Compositor 取代旧的单 AppMode：每帧 `build_scene` 合成所有窗口，
/// 指针事件经 `hit` 分发，标题栏拖动经 `begin_drag`/`drag_to`/`end_drag` 驱动。
#[derive(Debug)]
pub struct Compositor {
    pub workspace: Workspace,
    /// 正在拖动的窗口 + 上次指针位置（None = 没在拖）。
    drag: Option<(WindowId, Point)>,
}

impl Compositor {
    /// 新建合成器（area = 去掉顶栏后留给窗口的可用区）。
    pub fn new(area: Rect) -> Self {
        Self {
            workspace: Workspace::new(area),
            drag: None,
        }
    }

    /// 打开一个窗口（透传 Workspace::open·返回 id）。
    pub fn open(
        &mut self,
        kind: WindowKind,
        title: impl Into<String>,
        frame: Option<Rect>,
    ) -> WindowId {
        self.workspace.open(kind, title, frame)
    }

    /// 指针按下命中分发：返回命中部位（None = 点在桌面空白）。
    ///
    /// 一律先 raise 命中窗口获焦；命中标题栏额外开始拖动。
    pub fn hit(&mut self, px: f64, py: f64) -> Option<WindowHit> {
        let id = self.workspace.hit_window(px, py)?;
        let frame = self.workspace.window(id)?.frame;

        // 命中窗即获焦（提到 z 栈顶）。
        self.workspace.raise(id);

        // 标题栏内：先看是否命中交通灯按钮，否则视为标题栏拖动区。
        if py < frame.y + Deco::TITLEBAR_H {
            let cy = frame.y + Deco::TITLEBAR_H / 2.0;
            for (i, hit) in [
                WindowHit::Close(id),
                WindowHit::Minimize(id),
                WindowHit::Zoom(id),
            ]
            .into_iter()
            .enumerate()
            {
                let cx = frame.x + Deco::LIGHT_X0 + Deco::LIGHT_GAP * i as f64;
                let dx = px - cx;
                let dy = py - cy;
                // 命中半径放宽到按钮半径 +3px（指头友好）。
                if dx * dx + dy * dy <= (Deco::LIGHT_R + 3.0).powi(2) {
                    return Some(hit);
                }
            }
            self.drag = Some((id, Point::new(px, py)));
            return Some(WindowHit::Titlebar(id));
        }

        Some(WindowHit::Content(id))
    }

    /// 拖动中指针移动：若正在拖标题栏则平移该窗（夹在工作区内·透传 Workspace::drag_window）。
    pub fn drag_to(&mut self, px: f64, py: f64) {
        if let Some((id, last)) = self.drag {
            let dx = px - last.x;
            let dy = py - last.y;
            self.workspace.drag_window(id, dx, dy);
            self.drag = Some((id, Point::new(px, py)));
        }
    }

    /// 指针松开：结束拖动。
    pub fn end_drag(&mut self) {
        self.drag = None;
    }

    /// 是否正在拖动窗口。
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 处理交通灯按钮动作（关闭/最小化·MVP zoom 暂只占位）。
    pub fn apply_hit(&mut self, hit: WindowHit) {
        match hit {
            WindowHit::Close(id) => {
                self.workspace.close(id);
            }
            WindowHit::Minimize(id) => {
                self.workspace.set_minimized(id, true);
            }
            // Titlebar/Content/Zoom 不在此处理（拖动/获焦/内容分发各走各路）。
            _ => {}
        }
    }

    /// 合成所有窗口到一个 vello Scene（桌面背景 + 逐窗 z 序装饰 + 占位内容）。
    pub fn build_scene(&self, text: &mut TextRenderer, screen_w: f64, screen_h: f64) -> Scene {
        let mut scene = Scene::new();

        // 1. 桌面背景（macOS 浅灰画布·顶栏区先用同色·MVP 不画 dock/menubar）。
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            style::BG_CANVAS,
            None,
            &KRect::new(0.0, 0.0, screen_w, screen_h),
        );
        // 顶栏：半透明白条（macOS menubar 观感占位）。
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgba8(255, 255, 255, 200),
            None,
            &KRect::new(0.0, 0.0, screen_w, self.workspace.area.y),
        );

        // 2. 逐窗口按 z 序（render_rects 已按栈序·尾即最顶焦点窗）合成。
        let focused = self.workspace.focused();
        for (id, rect) in self.workspace.render_rects() {
            if let Some(win) = self.workspace.window(id) {
                draw_window(&mut scene, text, win, rect, Some(id) == focused);
            }
        }

        scene
    }
}

// ─── 单窗装饰 + 占位内容绘制 ────────────────────────────────────────────────

/// 画一个完整窗口：软阴影 + 圆角白卡 + 标题栏 + 交通灯 + 标题 + 占位内容。
fn draw_window(
    scene: &mut Scene,
    text: &mut TextRenderer,
    win: &Window,
    rect: Rect,
    focused: bool,
) {
    let k = KRect::new(rect.x, rect.y, rect.right(), rect.bottom());

    // 1. 卡片底（软阴影 + 白底 + 发丝线边框）。焦点窗用更明显的浮起阴影。
    let elev = if focused {
        Elevation::Floating
    } else {
        Elevation::Card
    };
    style::draw_card(scene, &k, Deco::RADIUS, elev);

    // 2. 标题栏：顶部圆角条（极浅灰·与内容区分隔）。用圆角矩形顶部 + 直角底部拼。
    let tb_bottom = rect.y + Deco::TITLEBAR_H;
    // 顶部圆角部分。
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        style::SURFACE_SUBTLE,
        None,
        &RoundedRect::new(rect.x, rect.y, rect.right(), tb_bottom, Deco::RADIUS),
    );
    // 圆角下方补一条直角覆盖（让标题栏底是平的·与内容区贴齐）。
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        style::SURFACE_SUBTLE,
        None,
        &KRect::new(rect.x, rect.y + Deco::RADIUS, rect.right(), tb_bottom),
    );
    // 标题栏底分隔发丝线。
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        style::DIVIDER,
        None,
        &KRect::new(rect.x, tb_bottom - 1.0, rect.right(), tb_bottom),
    );

    // 3. 交通灯（红/黄/绿·失焦时灰化·macOS 行为）。
    let cy = rect.y + Deco::TITLEBAR_H / 2.0;
    let lights = if focused {
        [
            style::SYSTEM_RED,
            style::SYSTEM_ORANGE,
            style::SYSTEM_GREEN,
        ]
    } else {
        let g = Color::from_rgba8(206, 206, 210, 255);
        [g, g, g]
    };
    for (i, color) in lights.into_iter().enumerate() {
        let cx = rect.x + Deco::LIGHT_X0 + Deco::LIGHT_GAP * i as f64;
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            color,
            None,
            &Circle::new(Point::new(cx, cy), Deco::LIGHT_R),
        );
    }

    // 4. 标题（居中·标题栏内·失焦淡化）。
    let title_color = if focused {
        Color::from_rgba8(40, 40, 44, 255)
    } else {
        Color::from_rgba8(150, 150, 156, 255)
    };
    let tm = text.measure_w(&win.title, 14.0, FontWeight::Semibold);
    let tx = rect.x + (rect.w - tm.width) / 2.0;
    let ty = rect.y + (Deco::TITLEBAR_H - tm.line_height) / 2.0;
    text.draw_text_w(scene, &win.title, tx, ty, 14.0, title_color, FontWeight::Semibold);

    // 5. 占位内容区（MVP：种类说明 + 一块占位卡·后续替换为真实 *_ui 渲染）。
    draw_placeholder_content(scene, text, win, rect, tb_bottom);
}

/// 内容区占位绘制（按 WindowKind 给一段说明·真实页接入前的骨架内容）。
fn draw_placeholder_content(
    scene: &mut Scene,
    text: &mut TextRenderer,
    win: &Window,
    rect: Rect,
    content_top: f64,
) {
    let (heading, body) = match win.kind {
        WindowKind::Conversation => ("对话", "Agent 对话主窗内容区（占位）"),
        WindowKind::Dashboard => ("系统健康", "系统资源 / agent 状态一屏（占位）"),
        WindowKind::Installer => ("安装器", "装机引导内容区（占位）"),
        WindowKind::Firstboot => ("首次配置", "网络 / 身份 / LLM 首配（占位）"),
    };

    let pad = 24.0;
    let cx = rect.x + pad;
    let cy = content_top + pad;

    text.draw_text_w(
        scene,
        heading,
        cx,
        cy,
        22.0,
        Color::from_rgba8(28, 28, 30, 255),
        FontWeight::Semibold,
    );
    text.draw_text(
        scene,
        body,
        cx,
        cy + 34.0,
        15.0,
        Color::from_rgba8(110, 110, 116, 255),
    );

    // 占位内容卡（内容区里画一块浅卡·示意「真实页将渲到此区」）。
    let card_top = cy + 70.0;
    let card = KRect::new(cx, card_top, rect.right() - pad, rect.bottom() - pad);
    if card.height() > 20.0 && card.width() > 20.0 {
        style::draw_card(scene, &card, 10.0, Elevation::Card);
    }
}

// ─── 测试（纯命中/拖动逻辑·不依赖 GPU·跨平台可跑）──────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn comp() -> Compositor {
        Compositor::new(Rect::new(0.0, 40.0, 1920.0, 1040.0))
    }

    #[test]
    fn hit_titlebar_starts_drag_and_focuses() {
        let mut c = comp();
        let a = c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        let b = c.open(WindowKind::Dashboard, "B", Some(Rect::new(600.0, 100.0, 400.0, 300.0)));
        assert_eq!(c.workspace.focused(), Some(b));
        // 点 A 的标题栏空白处（避开交通灯·x=250 在标题中段）。
        let hit = c.hit(250.0, 115.0);
        assert_eq!(hit, Some(WindowHit::Titlebar(a)));
        assert_eq!(c.workspace.focused(), Some(a)); // 点后获焦
        assert!(c.is_dragging());
    }

    #[test]
    fn hit_close_button() {
        let mut c = comp();
        let a = c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        // 红灯圆心 = (100+20, 100+19) = (120,119)。
        let hit = c.hit(120.0, 119.0);
        assert_eq!(hit, Some(WindowHit::Close(a)));
        c.apply_hit(hit.unwrap());
        assert_eq!(c.workspace.visible_count(), 0);
    }

    #[test]
    fn hit_minimize_button() {
        let mut c = comp();
        let a = c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        // 黄灯圆心 = (100+40, 119) = (140,119)。
        let hit = c.hit(140.0, 119.0);
        assert_eq!(hit, Some(WindowHit::Minimize(a)));
        c.apply_hit(hit.unwrap());
        assert_eq!(c.workspace.visible_count(), 0);
    }

    #[test]
    fn hit_content_focuses_only() {
        let mut c = comp();
        let a = c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        let hit = c.hit(250.0, 250.0); // 内容区
        assert_eq!(hit, Some(WindowHit::Content(a)));
        assert!(!c.is_dragging());
    }

    #[test]
    fn drag_moves_focused_window() {
        let mut c = comp();
        let a = c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        c.hit(250.0, 115.0); // 抓标题栏
        c.drag_to(300.0, 165.0); // +50,+50
        let f = c.workspace.window(a).unwrap().frame;
        assert_eq!(f.x, 150.0);
        assert_eq!(f.y, 150.0);
        c.end_drag();
        assert!(!c.is_dragging());
        // 松手后移动不再生效。
        c.drag_to(400.0, 265.0);
        assert_eq!(c.workspace.window(a).unwrap().frame.x, 150.0);
    }

    #[test]
    fn hit_desktop_returns_none() {
        let mut c = comp();
        c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        assert_eq!(c.hit(1800.0, 900.0), None);
    }

    #[test]
    fn overlap_hit_picks_topmost() {
        let mut c = comp();
        let _a = c.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        let b = c.open(WindowKind::Dashboard, "B", Some(Rect::new(200.0, 150.0, 400.0, 300.0)));
        // 重叠内容区 → 栈顶 b。
        assert_eq!(c.hit(300.0, 250.0), Some(WindowHit::Content(b)));
    }
}
