//! 显示器 / HiDPI / 多显示器 / 热插拔数据模型（E-3 / E-4 / E-5·跨平台·零图形依赖）
//!
//! 三件事一处建模（共享 connector / scale / 排布概念）：
//!   E-3 HiDPI 缩放：每个显示器一个 scale_factor（1.0 / 1.5 / 2.0…），逻辑坐标 ×scale =
//!       物理像素。窗口模型用逻辑坐标，render 时按所在显示器 scale 放大（vello Affine::scale）。
//!   E-4 多显示器：枚举多个 DRM connector，每个一块独立 scanout 缓冲；本模型给每个显示器
//!       分配「全局逻辑坐标空间」中的一块 region（横向拼接），compositor 据此把窗口分派到屏。
//!   E-5 热插拔：DRM hotplug（udev）事件 → connected 列表增删 → 重算全局布局（reflow）。
//!
//! 本模块纯数据模型 + 布局重算纯逻辑（无 cfg 门、无 DRM/udev IO、无图形依赖）。
//! 真正的 drm connector 枚举 / scanout / udev hotplug 监听在 drm_backend.rs（Linux-only·宇验），
//! 把硬件探测结果灌进本模型（与 dashboard 探针同范式），本模型负责布局与 scale 决策。

use super::window::Rect;

// ─── 单个显示器 ───────────────────────────────────────────────────────────

/// 一块物理显示器（DRM connector·物理分辨率 + HiDPI scale + 全局逻辑 region）。
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// connector 标识（如 "eDP-1" / "HDMI-A-1" / "DP-2"·热插拔后稳定）。
    pub connector: String,
    /// 物理分辨率宽（像素·DRM mode）。
    pub phys_w: u32,
    /// 物理分辨率高（像素）。
    pub phys_h: u32,
    /// HiDPI 缩放因子（逻辑→物理·E-3）。如 4K 13寸笔记本常 2.0，1080p 外接 1.0。
    pub scale: f32,
    /// 是否当前已连接（热插拔·E-5）。
    pub connected: bool,
    /// 在全局逻辑坐标空间中分得的 region（E-4·由 DisplayLayout::reflow 计算·逻辑像素）。
    pub region: Rect,
}

impl Display {
    /// 逻辑分辨率（物理 ÷ scale·E-3·窗口/UI 用逻辑像素布局）。
    pub fn logical_w(&self) -> f64 {
        self.phys_w as f64 / self.scale as f64
    }

    pub fn logical_h(&self) -> f64 {
        self.phys_h as f64 / self.scale as f64
    }
}

// ─── 显示器集合 + 全局布局 ─────────────────────────────────────────────────

/// 多显示器布局（全部探测到的显示器 + 主显索引）。
///
/// compositor 进入时由 drm_backend 探测结果构造；热插拔事件调 `set_connected` 后调
/// `reflow()` 重算全局逻辑坐标排布（横向从左到右拼接已连接显示器·逻辑像素）。
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayLayout {
    displays: Vec<Display>,
    /// 主显示器索引（首配 GUI / dock 落在主显·默认第一个已连接）。
    primary: usize,
}

impl DisplayLayout {
    /// 单显示器布局（最常见·笔记本/单屏·E-3 scale 直接传入）。
    pub fn single(connector: impl Into<String>, phys_w: u32, phys_h: u32, scale: f32) -> Self {
        let mut layout = Self {
            displays: vec![Display {
                connector: connector.into(),
                phys_w,
                phys_h,
                scale,
                connected: true,
                region: Rect::new(0.0, 0.0, 0.0, 0.0),
            }],
            primary: 0,
        };
        layout.reflow();
        layout
    }

    /// 从探测到的显示器列表构造（多显·E-4）。空列表 → 退化空布局（不 panic）。
    pub fn from_displays(displays: Vec<Display>) -> Self {
        let mut layout = Self {
            displays,
            primary: 0,
        };
        layout.reflow();
        layout
    }

    /// 重算全局逻辑坐标排布（E-4 / E-5 核心）：已连接显示器按 connector 名序横向拼接，
    /// 每个显示器的 region.x 累加前面已连接者的逻辑宽度，未连接者 region 清零且不占位。
    /// primary 重新指向第一个已连接显示器（原主显拔掉时自动迁移·E-5）。
    pub fn reflow(&mut self) {
        let mut cursor_x = 0.0_f64;
        let mut first_connected: Option<usize> = None;
        // 先收集 (index, logical_w, logical_h)，避免可变借用冲突。
        let mut plan: Vec<(usize, f64, f64)> = Vec::new();
        for (i, d) in self.displays.iter().enumerate() {
            if d.connected {
                if first_connected.is_none() {
                    first_connected = Some(i);
                }
                plan.push((i, d.logical_w(), d.logical_h()));
            }
        }
        for (i, lw, lh) in plan {
            self.displays[i].region = Rect::new(cursor_x, 0.0, lw, lh);
            cursor_x += lw;
        }
        for d in self.displays.iter_mut() {
            if !d.connected {
                d.region = Rect::new(0.0, 0.0, 0.0, 0.0);
            }
        }
        // primary 迁移到第一个已连接显示器（原主显被拔时·E-5）。
        if let Some(idx) = first_connected {
            if !self.displays.get(self.primary).map(|d| d.connected).unwrap_or(false) {
                self.primary = idx;
            }
        }
    }

    /// 热插拔：按 connector 设置连接状态，自动 reflow（E-5）。
    /// 不存在的 connector = 新接入设备 → 调用方应先 `attach` 再 set_connected。
    pub fn set_connected(&mut self, connector: &str, connected: bool) {
        if let Some(d) = self.displays.iter_mut().find(|d| d.connector == connector) {
            d.connected = connected;
        }
        self.reflow();
    }

    /// 热插拔接入新显示器（之前没探测到的·E-5·接入后 reflow 分配 region）。
    pub fn attach(&mut self, display: Display) {
        // 同名 connector 已存在 → 更新其状态（重新插回同口）。
        if let Some(d) = self.displays.iter_mut().find(|d| d.connector == display.connector) {
            *d = display;
        } else {
            self.displays.push(display);
        }
        self.reflow();
    }

    /// 已连接显示器（含其全局 region·compositor 逐屏 scanout 用）。
    pub fn connected(&self) -> Vec<&Display> {
        self.displays.iter().filter(|d| d.connected).collect()
    }

    /// 已连接显示器数量。
    pub fn connected_count(&self) -> usize {
        self.displays.iter().filter(|d| d.connected).count()
    }

    /// 主显示器（首配 / dock 落点·None = 无任何显示器连接·E-5 全拔极端态）。
    pub fn primary(&self) -> Option<&Display> {
        self.displays.get(self.primary).filter(|d| d.connected)
    }

    /// 全局逻辑桌面总区域（所有已连接显示器 region 的并集包围盒·窗口工作区上界）。
    pub fn desktop_bounds(&self) -> Rect {
        let connected = self.connected();
        if connected.is_empty() {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        }
        let max_right = connected.iter().map(|d| d.region.right()).fold(0.0_f64, f64::max);
        let max_bottom = connected
            .iter()
            .map(|d| d.region.bottom())
            .fold(0.0_f64, f64::max);
        Rect::new(0.0, 0.0, max_right, max_bottom)
    }

    /// 给定全局逻辑坐标点，返回它落在哪块显示器（命中分屏渲染分派·E-4）。
    pub fn display_at(&self, px: f64, py: f64) -> Option<&Display> {
        self.displays
            .iter()
            .find(|d| d.connected && d.region.contains(px, py))
    }

    pub fn displays(&self) -> &[Display] {
        &self.displays
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidpi_logical_resolution() {
        // 4K 屏 scale 2.0 → 逻辑 1920x1080（E-3）
        let l = DisplayLayout::single("eDP-1", 3840, 2160, 2.0);
        let d = l.primary().unwrap();
        assert_eq!(d.logical_w(), 1920.0);
        assert_eq!(d.logical_h(), 1080.0);
    }

    #[test]
    fn single_display_region_at_origin() {
        let l = DisplayLayout::single("eDP-1", 1920, 1080, 1.0);
        assert_eq!(l.primary().unwrap().region, Rect::new(0.0, 0.0, 1920.0, 1080.0));
        assert_eq!(l.desktop_bounds(), Rect::new(0.0, 0.0, 1920.0, 1080.0));
    }

    #[test]
    fn dual_display_horizontal_tiling() {
        // 主屏 1920 逻辑宽 + 外接 2560 → 第二块从 x=1920 起（E-4）
        let l = DisplayLayout::from_displays(vec![
            Display { connector: "eDP-1".into(), phys_w: 1920, phys_h: 1080, scale: 1.0, connected: true, region: Rect::new(0.0,0.0,0.0,0.0) },
            Display { connector: "HDMI-A-1".into(), phys_w: 2560, phys_h: 1440, scale: 1.0, connected: true, region: Rect::new(0.0,0.0,0.0,0.0) },
        ]);
        assert_eq!(l.connected_count(), 2);
        let second = &l.displays()[1];
        assert_eq!(second.region.x, 1920.0);
        assert_eq!(l.desktop_bounds().w, 1920.0 + 2560.0);
        // 命中分派：x=2000 落在第二块
        assert_eq!(l.display_at(2000.0, 100.0).unwrap().connector, "HDMI-A-1");
    }

    #[test]
    fn hotplug_disconnect_reflows_and_migrates_primary() {
        let mut l = DisplayLayout::from_displays(vec![
            Display { connector: "eDP-1".into(), phys_w: 1920, phys_h: 1080, scale: 1.0, connected: true, region: Rect::new(0.0,0.0,0.0,0.0) },
            Display { connector: "HDMI-A-1".into(), phys_w: 2560, phys_h: 1440, scale: 1.0, connected: true, region: Rect::new(0.0,0.0,0.0,0.0) },
        ]);
        // 拔掉主显 eDP-1（E-5）→ primary 迁移到 HDMI·desktop 收缩
        l.set_connected("eDP-1", false);
        assert_eq!(l.connected_count(), 1);
        assert_eq!(l.primary().unwrap().connector, "HDMI-A-1");
        // 重新 reflow 后唯一已连接者回到 x=0
        assert_eq!(l.primary().unwrap().region.x, 0.0);
        assert_eq!(l.desktop_bounds().w, 2560.0);
    }

    #[test]
    fn hotplug_attach_new_display() {
        let mut l = DisplayLayout::single("eDP-1", 1920, 1080, 1.0);
        assert_eq!(l.connected_count(), 1);
        // 插入新外接屏（E-5）
        l.attach(Display { connector: "DP-1".into(), phys_w: 1920, phys_h: 1080, scale: 1.0, connected: true, region: Rect::new(0.0,0.0,0.0,0.0) });
        assert_eq!(l.connected_count(), 2);
        // 新屏排在主屏右侧
        assert_eq!(l.display_at(2500.0, 100.0).unwrap().connector, "DP-1");
    }

    #[test]
    fn all_displays_disconnected_no_panic() {
        let mut l = DisplayLayout::single("eDP-1", 1920, 1080, 1.0);
        l.set_connected("eDP-1", false);
        assert_eq!(l.connected_count(), 0);
        assert!(l.primary().is_none());
        assert_eq!(l.desktop_bounds(), Rect::new(0.0, 0.0, 0.0, 0.0));
        assert!(l.display_at(0.0, 0.0).is_none());
    }

    #[test]
    fn reattach_same_connector_updates_in_place() {
        let mut l = DisplayLayout::single("eDP-1", 1920, 1080, 1.0);
        l.set_connected("eDP-1", false);
        // 同口重新插回（更高分辨率）
        l.attach(Display { connector: "eDP-1".into(), phys_w: 3840, phys_h: 2160, scale: 2.0, connected: true, region: Rect::new(0.0,0.0,0.0,0.0) });
        assert_eq!(l.displays().len(), 1); // 不新增·原地更新
        assert_eq!(l.primary().unwrap().logical_w(), 1920.0);
    }
}
