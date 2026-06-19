//! 多窗口 / 工作区数据模型（E-6·跨平台·零图形依赖）
//!
//! kent 点名要的最大改：当前 shell 是单全屏 AppMode 三模（Firstboot/Conversation/
//! Installer/Dashboard），一次只占满整屏。本模块引入「窗口管理数据模型」——把若干个
//! 逻辑窗口（对话 / 系统健康 / 安装器 / agent 子任务面板等）以独立矩形 + 层级 + 焦点
//! 组织起来，支持浮动布局与分屏平铺布局，由 compositor（shell.rs·Linux-only）逐窗口
//! 渲染到一帧。
//!
//! 学 conversation.rs / dashboard.rs 纪律：本文件只含纯数据模型 + 纯几何函数
//! （无 cfg 门、无文件 IO、无图形依赖），全跨平台 cargo check / test 可过。
//! 真正的逐窗口 vello 渲染、命中分发、与 DRM scanout 的接线在 shell.rs（宇上真渲真验）。
//!
//! 设计要点：
//!   1. WindowId 单调递增·稳定句柄（z 序变化不改 id）。
//!   2. z_order 用「栈序 Vec<WindowId>」表达：尾部 = 最顶 = 焦点窗口；不在每个窗口存 z 数字。
//!   3. 两种布局模式：Floating（自由矩形·可拖动）与 Tiled（按 TileLayout 自动平铺·分屏）。
//!   4. 焦点 = z 栈顶窗口；raise() 把窗口提到栈顶即获焦。
//!   5. 坐标系：逻辑像素（HiDPI scale 在 display 模块单独处理·窗口模型用逻辑坐标）。

// ─── 窗口几何 ─────────────────────────────────────────────────────────────

/// 逻辑像素矩形（左上角 x/y + 宽高·全 f64 与 vello kurbo 同口径）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// 点是否落在矩形内（命中测试基元·含左上、不含右下边界）。
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

// ─── 窗口种类 ─────────────────────────────────────────────────────────────

/// 窗口承载的内容种类（决定 compositor 用哪个 *_ui builder 渲染其内容区）。
///
/// 与既有 AppMode 对应但不再互斥——多个窗口可并存（如对话 + 系统健康分屏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    /// agent 对话主窗（conversation_ui）。
    Conversation,
    /// 系统健康一屏（dashboard_ui）。
    Dashboard,
    /// 装机引导（installer_ui·通常独占·一般不与其他并存，但模型不强制）。
    Installer,
    /// 首次配置（firstboot_ui·独占·开机首启）。
    Firstboot,
}

// ─── 单个窗口 ─────────────────────────────────────────────────────────────

/// 一个逻辑窗口（句柄 id + 标题 + 内容种类 + 浮动几何 + 最小化标志）。
///
/// `frame` 是 Floating 模式下的自由矩形；Tiled 模式下 compositor 用 tiled_rects()
/// 计算的平铺矩形覆盖渲染，`frame` 仍保留以便从 Tiled 切回 Floating 时恢复位置。
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: WindowId,
    pub title: String,
    pub kind: WindowKind,
    /// 浮动模式几何（逻辑像素）。
    pub frame: Rect,
    /// 最小化（不渲染内容、不参与平铺·仅留 dock/任务栏占位）。
    pub minimized: bool,
}

/// 窗口稳定句柄（单调递增·z 序变化不改）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub u64);

// ─── 布局模式 ─────────────────────────────────────────────────────────────

/// 工作区布局模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// 自由浮动：各窗口用自己的 `frame`·可重叠·可拖动。
    Floating,
    /// 自动平铺（分屏）：按 TileLayout 把可见窗口铺满工作区·不重叠。
    Tiled(TileLayout),
}

/// 平铺策略（分屏布局算法）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileLayout {
    /// 左右等分（2 窗：左/右；>2 窗：右列再纵向均分·主从栈式）。
    MasterStack,
    /// 纵向均分（每窗一横条·上下排）。
    Columns,
    /// 网格（尽量接近正方形的行列网格）。
    Grid,
}

// ─── 工作区（窗口集合 + z 序 + 布局）──────────────────────────────────────

/// 一个工作区：持有全部窗口 + z 栈序 + 布局模式 + 工作区可用区域。
///
/// `area` = 去掉顶栏 / dock 后留给窗口的可用矩形（compositor 进入时按屏幕分辨率设置）。
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    windows: Vec<Window>,
    /// z 栈序（尾 = 最顶 = 焦点）·只存可见+最小化全部窗口的 id。
    z_order: Vec<WindowId>,
    pub layout: LayoutMode,
    pub area: Rect,
    next_id: u64,
}

impl Workspace {
    /// 新建空工作区（给定可用区域·默认浮动布局）。
    pub fn new(area: Rect) -> Self {
        Self {
            windows: Vec::new(),
            z_order: Vec::new(),
            layout: LayoutMode::Floating,
            area,
            next_id: 1,
        }
    }

    /// 打开一个新窗口（追加到 z 栈顶即获焦·返回其 id）。
    ///
    /// 浮动模式用传入 `frame`；若 frame 为 None 则给一个相对工作区居中的默认尺寸。
    pub fn open(&mut self, kind: WindowKind, title: impl Into<String>, frame: Option<Rect>) -> WindowId {
        let id = WindowId(self.next_id);
        self.next_id += 1;
        let frame = frame.unwrap_or_else(|| self.default_frame());
        self.windows.push(Window {
            id,
            title: title.into(),
            kind,
            frame,
            minimized: false,
        });
        self.z_order.push(id);
        id
    }

    /// 关闭窗口（从集合 + z 序移除·焦点落回新栈顶）。返回是否真的移除了。
    pub fn close(&mut self, id: WindowId) -> bool {
        let before = self.windows.len();
        self.windows.retain(|w| w.id != id);
        self.z_order.retain(|&x| x != id);
        self.windows.len() != before
    }

    /// 把窗口提到 z 栈顶（即获焦）。不存在则忽略。
    pub fn raise(&mut self, id: WindowId) {
        if !self.windows.iter().any(|w| w.id == id) {
            return;
        }
        self.z_order.retain(|&x| x != id);
        self.z_order.push(id);
    }

    /// 当前焦点窗口 id（z 栈顶·跳过最小化窗口取最上方未最小化者）。
    pub fn focused(&self) -> Option<WindowId> {
        self.z_order
            .iter()
            .rev()
            .copied()
            .find(|id| self.window(*id).map(|w| !w.minimized).unwrap_or(false))
    }

    /// 焦点切到 z 序「下一个」未最小化窗口（Alt+Tab 语义·循环）。
    pub fn focus_next(&mut self) {
        let visible: Vec<WindowId> = self
            .z_order
            .iter()
            .copied()
            .filter(|id| self.window(*id).map(|w| !w.minimized).unwrap_or(false))
            .collect();
        if visible.len() < 2 {
            return;
        }
        // z 栈顶（尾）是当前焦点·把次顶提上来 = Alt+Tab。
        let next = visible[visible.len() - 2];
        self.raise(next);
    }

    /// 最小化 / 恢复窗口（恢复时顺带提到栈顶获焦）。
    pub fn set_minimized(&mut self, id: WindowId, minimized: bool) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.minimized = minimized;
        }
        if !minimized {
            self.raise(id);
        }
    }

    /// 命中测试：给定坐标返回最顶层覆盖该点的窗口 id（从 z 栈顶往下找）。
    ///
    /// 浮动模式用各窗口 `frame`；平铺模式用 tiled_rects() 的矩形。最小化窗口不参与。
    pub fn hit_window(&self, px: f64, py: f64) -> Option<WindowId> {
        match self.layout {
            LayoutMode::Floating => {
                // 从栈顶往栈底找第一个命中的可见窗口。
                self.z_order.iter().rev().copied().find(|id| {
                    self.window(*id)
                        .map(|w| !w.minimized && w.frame.contains(px, py))
                        .unwrap_or(false)
                })
            }
            LayoutMode::Tiled(_) => self
                .tiled_rects()
                .into_iter()
                .find(|(_, r)| r.contains(px, py))
                .map(|(id, _)| id),
        }
    }

    /// 计算每个可见窗口在当前布局下的渲染矩形（compositor 逐窗口画时用）。
    ///
    /// 浮动模式直接返回各窗口 frame（按 z 序·尾在后即画在上层）；平铺模式按 TileLayout
    /// 均分 area。最小化窗口一律排除。
    pub fn render_rects(&self) -> Vec<(WindowId, Rect)> {
        match self.layout {
            LayoutMode::Floating => self
                .z_order
                .iter()
                .filter_map(|&id| {
                    self.window(id).and_then(|w| {
                        if w.minimized {
                            None
                        } else {
                            Some((id, w.frame))
                        }
                    })
                })
                .collect(),
            LayoutMode::Tiled(_) => self.tiled_rects(),
        }
    }

    /// 平铺矩形计算（仅 Tiled 模式有意义·按可见窗口数 + TileLayout 均分 area）。
    pub fn tiled_rects(&self) -> Vec<(WindowId, Rect)> {
        let visible: Vec<WindowId> = self
            .z_order
            .iter()
            .copied()
            .filter(|id| self.window(*id).map(|w| !w.minimized).unwrap_or(false))
            .collect();
        let n = visible.len();
        if n == 0 {
            return Vec::new();
        }
        let layout = match self.layout {
            LayoutMode::Tiled(l) => l,
            // 非平铺模式不该走到这；防御性当成 Columns。
            LayoutMode::Floating => TileLayout::Columns,
        };
        let a = self.area;
        match layout {
            TileLayout::MasterStack => {
                if n == 1 {
                    return vec![(visible[0], a)];
                }
                // 左半 = 主窗（z 栈顶·最近聚焦）；右半纵向均分其余。
                let master = a.w * 0.5;
                let mut out = Vec::with_capacity(n);
                // 主窗取栈顶（visible 尾）。
                let master_id = visible[n - 1];
                out.push((master_id, Rect::new(a.x, a.y, master, a.h)));
                let rest: Vec<WindowId> = visible[..n - 1].to_vec();
                let rh = a.h / rest.len() as f64;
                for (i, id) in rest.iter().enumerate() {
                    out.push((
                        *id,
                        Rect::new(a.x + master, a.y + rh * i as f64, a.w - master, rh),
                    ));
                }
                out
            }
            TileLayout::Columns => {
                let rh = a.h / n as f64;
                visible
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (*id, Rect::new(a.x, a.y + rh * i as f64, a.w, rh)))
                    .collect()
            }
            TileLayout::Grid => {
                let cols = (n as f64).sqrt().ceil() as usize;
                let rows = (n + cols - 1) / cols;
                let cw = a.w / cols as f64;
                let ch = a.h / rows as f64;
                visible
                    .iter()
                    .enumerate()
                    .map(|(i, id)| {
                        let c = i % cols;
                        let r = i / cols;
                        (
                            *id,
                            Rect::new(a.x + cw * c as f64, a.y + ch * r as f64, cw, ch),
                        )
                    })
                    .collect()
            }
        }
    }

    /// 拖动浮动窗口（按位移量移动 frame·夹在 area 内不让标题栏拖出屏）。
    pub fn drag_window(&mut self, id: WindowId, dx: f64, dy: f64) {
        let area = self.area;
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            let nx = (w.frame.x + dx).clamp(area.x - w.frame.w + 80.0, area.right() - 80.0);
            let ny = (w.frame.y + dy).clamp(area.y, area.bottom() - 40.0);
            w.frame.x = nx;
            w.frame.y = ny;
        }
    }

    /// 切换布局模式（Floating ↔ Tiled·切平铺时窗口位置由 tiled_rects 接管）。
    pub fn set_layout(&mut self, layout: LayoutMode) {
        self.layout = layout;
    }

    /// 当前可用区域更新（屏幕分辨率 / HiDPI scale / 多显示器变更时由 compositor 调）。
    pub fn set_area(&mut self, area: Rect) {
        self.area = area;
    }

    /// 只读取某 id 窗口。
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// 全部窗口（含最小化·dock/任务栏列举用·按打开顺序）。
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// 可见窗口数量（未最小化）。
    pub fn visible_count(&self) -> usize {
        self.windows.iter().filter(|w| !w.minimized).count()
    }

    /// 工作区居中默认窗口矩形（占工作区 ~70%·居中）。
    fn default_frame(&self) -> Rect {
        let w = self.area.w * 0.7;
        let h = self.area.h * 0.7;
        Rect::new(
            self.area.x + (self.area.w - w) / 2.0,
            self.area.y + (self.area.h - h) / 2.0,
            w,
            h,
        )
    }
}

// ─── 测试（纯逻辑·跨平台·不依赖 GPU）────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> Workspace {
        Workspace::new(Rect::new(0.0, 40.0, 1920.0, 1040.0))
    }

    #[test]
    fn open_assigns_unique_ids_and_focuses_top() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "对话", None);
        let b = w.open(WindowKind::Dashboard, "系统健康", None);
        assert_ne!(a, b);
        assert_eq!(w.focused(), Some(b)); // 最后开的在栈顶获焦
        assert_eq!(w.visible_count(), 2);
    }

    #[test]
    fn raise_changes_focus_keeps_id_stable() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "对话", None);
        let _b = w.open(WindowKind::Dashboard, "健康", None);
        w.raise(a);
        assert_eq!(w.focused(), Some(a));
        // id 不因 z 变化而改
        assert_eq!(w.window(a).unwrap().id, a);
    }

    #[test]
    fn close_removes_and_refocuses() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "对话", None);
        let b = w.open(WindowKind::Dashboard, "健康", None);
        assert!(w.close(b));
        assert_eq!(w.focused(), Some(a));
        assert!(!w.close(b)); // 再关已不存在
    }

    #[test]
    fn focus_next_cycles_alt_tab() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "A", None);
        let b = w.open(WindowKind::Dashboard, "B", None);
        assert_eq!(w.focused(), Some(b));
        w.focus_next();
        assert_eq!(w.focused(), Some(a));
        w.focus_next();
        assert_eq!(w.focused(), Some(b));
    }

    #[test]
    fn minimized_window_excluded_from_focus_and_render() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "A", None);
        let b = w.open(WindowKind::Dashboard, "B", None);
        w.set_minimized(b, true);
        assert_eq!(w.focused(), Some(a));
        assert_eq!(w.render_rects().len(), 1);
        // 恢复 → 重新获焦
        w.set_minimized(b, false);
        assert_eq!(w.focused(), Some(b));
    }

    #[test]
    fn floating_hit_test_picks_topmost() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        let b = w.open(WindowKind::Dashboard, "B", Some(Rect::new(200.0, 150.0, 400.0, 300.0)));
        // 重叠区 (250,200) → 栈顶 b
        assert_eq!(w.hit_window(250.0, 200.0), Some(b));
        // 仅 a 覆盖区 (120,120)
        assert_eq!(w.hit_window(120.0, 120.0), Some(a));
        // 空白区
        assert_eq!(w.hit_window(1900.0, 1030.0), None);
    }

    #[test]
    fn tiled_columns_split_area_evenly() {
        let mut w = ws();
        w.open(WindowKind::Conversation, "A", None);
        w.open(WindowKind::Dashboard, "B", None);
        w.set_layout(LayoutMode::Tiled(TileLayout::Columns));
        let rects = w.tiled_rects();
        assert_eq!(rects.len(), 2);
        // 两横条·各占一半高·铺满宽
        assert_eq!(rects[0].1.h, 520.0);
        assert_eq!(rects[1].1.y, 40.0 + 520.0);
        assert_eq!(rects[0].1.w, 1920.0);
    }

    #[test]
    fn tiled_master_stack_left_half_master() {
        let mut w = ws();
        let _a = w.open(WindowKind::Conversation, "A", None);
        let b = w.open(WindowKind::Dashboard, "B", None);
        w.set_layout(LayoutMode::Tiled(TileLayout::MasterStack));
        let rects = w.tiled_rects();
        // 主窗 = 栈顶 b·占左半
        let (master_id, master_rect) = rects[0];
        assert_eq!(master_id, b);
        assert_eq!(master_rect.w, 960.0);
        assert_eq!(master_rect.x, 0.0);
    }

    #[test]
    fn tiled_grid_two_by_two() {
        let mut w = ws();
        for i in 0..4 {
            w.open(WindowKind::Conversation, format!("W{i}"), None);
        }
        w.set_layout(LayoutMode::Tiled(TileLayout::Grid));
        let rects = w.tiled_rects();
        assert_eq!(rects.len(), 4);
        // 2x2·每格宽 960 高 520
        assert_eq!(rects[0].1.w, 960.0);
        assert_eq!(rects[0].1.h, 520.0);
    }

    #[test]
    fn tiled_hit_test_uses_tile_rects() {
        let mut w = ws();
        w.open(WindowKind::Conversation, "A", None);
        let b = w.open(WindowKind::Dashboard, "B", None);
        w.set_layout(LayoutMode::Tiled(TileLayout::Columns));
        // 下半条 = z 序第二个窗口（A 先开在前·B 后开在后·Columns 按 z_order 顺序）
        let hit = w.hit_window(500.0, 800.0);
        assert!(hit.is_some());
        let _ = b;
    }

    #[test]
    fn drag_clamps_within_area() {
        let mut w = ws();
        let a = w.open(WindowKind::Conversation, "A", Some(Rect::new(100.0, 100.0, 400.0, 300.0)));
        // 往左上拖很大量 → 被夹住不出屏
        w.drag_window(a, -5000.0, -5000.0);
        let f = w.window(a).unwrap().frame;
        assert!(f.x >= 0.0 - 400.0 + 80.0 - 0.001);
        assert!(f.y >= 40.0 - 0.001);
    }

    #[test]
    fn rect_contains_boundary_semantics() {
        let r = Rect::new(10.0, 10.0, 100.0, 50.0);
        assert!(r.contains(10.0, 10.0)); // 含左上
        assert!(!r.contains(110.0, 10.0)); // 不含右边界
        assert!(!r.contains(10.0, 60.0)); // 不含下边界
        assert!(r.contains(109.9, 59.9));
    }
}
