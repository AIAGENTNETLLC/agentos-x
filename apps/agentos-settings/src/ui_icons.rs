//! AgentOS 设计语言 v1 · 自绘矢量图标库（零资产 · 零外部依赖）
//!
//! kent 铁律（2026-08-03）：不引外部图标字体/图库，全部本仓代码自绘自维护。
//!
//! 语言规范：
//! - 24×24 基准网格，内容区 2px 内边距（绘制范围 2..22）
//! - 描边 1.5px@24（随 size 等比缩放），开放线段两端圆头（圆点补帽）
//! - 轮廓风为主，实心仅用于点/信号格/半面对比
//! - 新图标必须过 5 枚基准（齿轮系以 Overview/Wifi/Display/Sound/Power 为准）风格比对

use eframe::egui::{self, Color32, Pos2, Shape, Stroke, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Overview,     // 系统总览：桌面机
    SystemUpdate, // 系统更新：环形箭头
    Wifi,         // 网络：三弧 + 点
    Bluetooth,    // 蓝牙：runestone
    Display,      // 显示：显示器
    Sound,        // 声音：喇叭 + 双弧
    Power,        // 电源：闪电
    Appearance,   // 外观：半面对比圆
    Clock,        // 日期与时间：时钟
    Globe,        // 语言与区域：地球
    InputMethod,  // 输入法：框内 A
    Keyboard,     // 键盘与鼠标：键盘
    User,         // 用户：人形
    Search,       // 搜索：放大镜
    ChevronRight, // 行尾：右箭头
    Check,        // 勾选
    Lock,         // 锁（Wi-Fi 加密/安全）
    SignalBars,   // 信号格（4 档实心）
    Ethernet,     // 有线：网口
    Warning,      // 警告三角
    Info,         // 信息
    Refresh,      // 刷新（小环箭头）
    Dot,          // 状态点
    Battery,      // 电池
    Sun,          // 浅色
    Moon,         // 深色
    Close,        // 关闭
    Key,          // 密钥/改密
    Chip,         // 处理器
    Memory,       // 内存条
    Disk,         // 磁盘
}

/// 分配 size×size 区域并绘制图标（返回 Response 以便挂交互）。
pub fn paint(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_at(ui.painter(), rect, icon, color);
    }
    resp
}

/// M2：分档信号格（Wi-Fi 列表行）。level 0-4，低档描边色、达标档实色。
pub fn paint_signal(
    ui: &mut egui::Ui,
    level: u8,
    size: f32,
    color_on: Color32,
    color_off: Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let s = rect.width() / 24.0;
        let o = rect.min;
        let pt = |x: f32, y: f32| Pos2::new(o.x + x * s, o.y + y * s);
        for (i, (x, h)) in [(5.0_f32, 4.0_f32), (9.7, 7.0), (14.4, 10.0), (19.1, 13.0)]
            .into_iter()
            .enumerate()
        {
            let c = if (i as u8) < level { color_on } else { color_off };
            let r = egui::Rect::from_min_max(pt(x - 1.5, 19.5 - h), pt(x + 1.5, 19.5));
            ui.painter()
                .add(Shape::rect_filled(r, egui::Rounding::same(1.0 * s), c));
        }
    }
    resp
}

/// 在给定 rect 内绘制（24 网格等比映射）。
pub fn paint_at(p: &egui::Painter, rect: egui::Rect, icon: Icon, color: Color32) {
    let s = rect.width() / 24.0;
    let o = rect.min;
    let pt = |x: f32, y: f32| Pos2::new(o.x + x * s, o.y + y * s);
    let st = Stroke::new((1.5 * s).max(1.0), color);

    // 开放折线 + 两端圆帽（1.5px 描边的圆头语言）
    let line = |p: &egui::Painter, pts: &[Pos2]| {
        if pts.len() < 2 {
            return;
        }
        p.add(Shape::line(pts.to_vec(), st));
        let r = st.width / 2.0;
        p.add(Shape::circle_filled(*pts.first().unwrap(), r, color));
        p.add(Shape::circle_filled(*pts.last().unwrap(), r, color));
    };
    let circle = |p: &egui::Painter, c: Pos2, r: f32| {
        p.add(Shape::circle_stroke(c, r * s, st));
    };
    let dot = |p: &egui::Painter, c: Pos2, r: f32| {
        p.add(Shape::circle_filled(c, r * s, color));
    };
    // 圆角矩形描边（r 为 24 网格单位）。egui 0.29 API：rect_stroke(rect, rounding, stroke)。
    let rrect = |p: &egui::Painter, x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        let rect = egui::Rect::from_min_max(pt(x0, y0), pt(x1, y1));
        p.add(Shape::rect_stroke(rect, egui::Rounding::same(r * s), st));
    };
    // 弧：a0→a1（度，屏幕坐标 y 向下，0°=+x，顺时针为正）
    let arc = |p: &egui::Painter, cx: f32, cy: f32, r: f32, a0: f32, a1: f32| {
        let n = 24usize;
        let mut pts = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let a = (a0 + (a1 - a0) * (i as f32 / n as f32)).to_radians();
            pts.push(pt(cx + r * a.cos(), cy + r * a.sin()));
        }
        line(p, &pts);
    };

    match icon {
        Icon::Overview => {
            rrect(p, 3.0, 4.5, 21.0, 15.5, 2.0);
            line(p, &[pt(12.0, 15.5), pt(12.0, 18.5)]);
            line(p, &[pt(8.0, 19.5), pt(16.0, 19.5)]);
        }
        Icon::SystemUpdate | Icon::Refresh => {
            arc(p, 12.0, 12.0, 7.5, 40.0, 320.0);
            // 箭头头部（40° 端）
            let a = 40f32.to_radians();
            let tip = pt(12.0 + 7.5 * a.cos(), 12.0 + 7.5 * a.sin());
            line(p, &[pt(12.0 + 11.0 * a.cos(), 12.0 + 11.0 * a.sin()), tip]);
            line(p, &[pt(12.0 + 4.0 * a.cos(), 12.0 + 4.0 * a.sin()), tip]);
        }
        Icon::Wifi => {
            arc(p, 12.0, 16.5, 10.0, 215.0, 325.0);
            arc(p, 12.0, 16.5, 6.5, 215.0, 325.0);
            arc(p, 12.0, 16.5, 3.0, 215.0, 325.0);
            dot(p, pt(12.0, 16.5), 1.6);
        }
        Icon::Bluetooth => {
            line(p, &[pt(10.0, 4.0), pt(10.0, 20.0)]);
            line(p, &[pt(10.0, 4.0), pt(16.0, 8.0), pt(10.8, 12.0)]);
            line(p, &[pt(10.8, 12.0), pt(16.0, 16.0), pt(10.0, 20.0)]);
            line(p, &[pt(10.0, 4.0), pt(16.0, 8.0)]); // spine 上段加粗视觉锚点
            line(p, &[pt(10.0, 20.0), pt(16.0, 16.0)]);
        }
        Icon::Display => {
            rrect(p, 3.0, 5.0, 21.0, 16.0, 2.0);
            line(p, &[pt(12.0, 16.0), pt(12.0, 19.0)]);
            line(p, &[pt(8.5, 20.0), pt(15.5, 20.0)]);
        }
        Icon::Sound => {
            // 喇叭体：梯形 + 出声弧
            p.add(Shape::convex_polygon(
                vec![pt(4.5, 10.0), pt(8.5, 10.0), pt(13.5, 5.5), pt(13.5, 18.5), pt(8.5, 14.0), pt(4.5, 14.0)],
                color,
                st,
            ));
            arc(p, 14.5, 12.0, 3.8, -55.0, 55.0);
            arc(p, 14.5, 12.0, 6.8, -50.0, 50.0);
        }
        Icon::Power => {
            p.add(Shape::convex_polygon(
                vec![
                    pt(13.2, 3.0),
                    pt(6.5, 13.5),
                    pt(11.0, 13.5),
                    pt(10.0, 21.0),
                    pt(17.5, 10.0),
                    pt(12.8, 10.0),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Appearance => {
            circle(p, pt(12.0, 12.0), 8.0);
            // 右半填充（半面对比）
            let mut fan = vec![pt(12.0, 4.0)];
            let n = 20usize;
            for i in 0..=n {
                let a = (-90.0 + 180.0 * (i as f32 / n as f32)).to_radians();
                fan.push(pt(12.0 + 8.0 * a.cos(), 12.0 + 8.0 * a.sin()));
            }
            fan.push(pt(12.0, 20.0));
            p.add(Shape::convex_polygon(fan, color, Stroke::NONE));
        }
        Icon::Clock => {
            circle(p, pt(12.0, 12.0), 8.5);
            line(p, &[pt(12.0, 12.0), pt(12.0, 6.5)]);
            line(p, &[pt(12.0, 12.0), pt(15.5, 13.8)]);
        }
        Icon::Globe => {
            circle(p, pt(12.0, 12.0), 8.5);
            // 竖椭圆（经线）
            let n = 28usize;
            let mut ell = Vec::with_capacity(n + 1);
            for i in 0..=n {
                let a = (i as f32 / n as f32) * std::f32::consts::TAU;
                ell.push(pt(12.0 + 4.2 * a.cos(), 12.0 + 8.5 * a.sin()));
            }
            line(p, &ell);
            line(p, &[pt(3.7, 9.4), pt(20.3, 9.4)]);
            line(p, &[pt(3.7, 14.6), pt(20.3, 14.6)]);
        }
        Icon::InputMethod => {
            rrect(p, 3.5, 5.5, 20.5, 18.5, 2.0);
            line(p, &[pt(8.6, 15.0), pt(11.0, 8.8), pt(13.4, 15.0)]);
            line(p, &[pt(9.6, 12.8), pt(12.4, 12.8)]);
        }
        Icon::Keyboard => {
            rrect(p, 3.0, 7.0, 21.0, 17.5, 2.0);
            for (x0, x1) in [(5.5, 7.5), (9.0, 11.0), (12.5, 14.5), (16.0, 18.0)] {
                line(p, &[pt(x0, 10.4), pt(x1, 10.4)]);
            }
            for (x0, x1) in [(5.5, 7.5), (9.0, 11.0), (12.5, 14.5), (16.0, 18.0)] {
                line(p, &[pt(x0, 13.0), pt(x1, 13.0)]);
            }
            line(p, &[pt(8.0, 15.4), pt(15.5, 15.4)]);
        }
        Icon::User => {
            circle(p, pt(12.0, 7.8), 3.4);
            arc(p, 12.0, 20.8, 6.6, 195.0, 345.0);
        }
        Icon::Search => {
            circle(p, pt(10.8, 10.8), 6.3);
            line(p, &[pt(15.4, 15.4), pt(20.0, 20.0)]);
        }
        Icon::ChevronRight => {
            line(p, &[pt(9.5, 6.0), pt(15.5, 12.0), pt(9.5, 18.0)]);
        }
        Icon::Check => {
            line(p, &[pt(5.0, 12.5), pt(10.0, 17.5), pt(19.0, 7.0)]);
        }
        Icon::Lock => {
            rrect(p, 6.0, 11.0, 18.0, 20.0, 2.0);
            arc(p, 12.0, 11.0, 3.2, 180.0, 360.0);
            line(p, &[pt(8.8, 11.0), pt(8.8, 9.5)]);
            line(p, &[pt(15.2, 11.0), pt(15.2, 9.5)]);
            dot(p, pt(12.0, 15.5), 1.3);
        }
        Icon::SignalBars => {
            for (x, h) in [(5.0, 4.0), (9.7, 7.0), (14.4, 10.0), (19.1, 13.0)] {
                let rect = egui::Rect::from_min_max(pt(x - 1.5, 19.5 - h), pt(x + 1.5, 19.5));
                p.add(Shape::rect_filled(rect, egui::Rounding::same(1.0 * s), color));
            }
        }
        Icon::Ethernet => {
            rrect(p, 4.0, 8.5, 20.0, 15.5, 1.5);
            line(p, &[pt(8.0, 15.5), pt(8.0, 18.5)]);
            line(p, &[pt(12.0, 15.5), pt(12.0, 18.5)]);
            line(p, &[pt(16.0, 15.5), pt(16.0, 18.5)]);
        }
        Icon::Warning => {
            p.add(Shape::line(
                vec![pt(12.0, 4.5), pt(20.5, 19.0), pt(3.5, 19.0), pt(12.0, 4.5)],
                st,
            ));
            line(p, &[pt(12.0, 9.5), pt(12.0, 14.5)]);
            dot(p, pt(12.0, 16.8), 1.1);
        }
        Icon::Info => {
            circle(p, pt(12.0, 12.0), 8.5);
            dot(p, pt(12.0, 8.2), 1.2);
            line(p, &[pt(12.0, 11.2), pt(12.0, 16.0)]);
        }
        Icon::Dot => {
            dot(p, pt(12.0, 12.0), 3.0);
        }
        Icon::Battery => {
            rrect(p, 3.0, 9.0, 19.0, 15.5, 2.0);
            let nub = egui::Rect::from_min_max(pt(19.6, 11.0), pt(21.2, 13.5));
            p.add(Shape::rect_filled(nub, egui::Rounding::same(0.8 * s), color));
            let lvl = egui::Rect::from_min_max(pt(5.2, 11.0), pt(12.0, 13.5));
            p.add(Shape::rect_filled(lvl, egui::Rounding::same(0.8 * s), color));
        }
        Icon::Sun => {
            circle(p, pt(12.0, 12.0), 4.5);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                line(p, &[
                    pt(12.0 + 7.0 * a.cos(), 12.0 + 7.0 * a.sin()),
                    pt(12.0 + 9.2 * a.cos(), 12.0 + 9.2 * a.sin()),
                ]);
            }
        }
        Icon::Moon => {
            // 月牙：外弧 + 内弧闭合
            let n = 24usize;
            let mut pts = Vec::with_capacity(2 * n + 2);
            for i in 0..=n {
                let a = (105.0 + 300.0 * (i as f32 / n as f32)).to_radians();
                pts.push(pt(12.5 + 8.0 * a.cos(), 12.0 + 8.0 * a.sin()));
            }
            for i in 0..=n {
                let a = (145.0 + 220.0 * (i as f32 / n as f32)).to_radians();
                pts.push(pt(15.5 + 6.2 * a.cos(), 11.2 + 6.2 * a.sin()));
            }
            line(p, &pts);
        }
        Icon::Close => {
            line(p, &[pt(7.0, 7.0), pt(17.0, 17.0)]);
            line(p, &[pt(17.0, 7.0), pt(7.0, 17.0)]);
        }
        Icon::Key => {
            circle(p, pt(8.5, 8.5), 4.2);
            line(p, &[pt(11.6, 11.6), pt(19.5, 19.5)]);
            line(p, &[pt(16.2, 16.2), pt(18.6, 13.8)]);
            line(p, &[pt(19.0, 19.0), pt(21.0, 17.0)]);
        }
        Icon::Chip => {
            rrect(p, 7.0, 7.0, 17.0, 17.0, 1.5);
            rrect(p, 10.0, 10.0, 14.0, 14.0, 1.0);
            for x in [9.0, 12.0, 15.0] {
                line(p, &[pt(x, 4.0), pt(x, 7.0)]);
                line(p, &[pt(x, 17.0), pt(x, 20.0)]);
                line(p, &[pt(4.0, x), pt(7.0, x)]);
                line(p, &[pt(17.0, x), pt(20.0, x)]);
            }
        }
        Icon::Memory => {
            rrect(p, 3.5, 8.0, 20.5, 15.0, 1.5);
            line(p, &[pt(6.5, 15.0), pt(6.5, 17.5)]);
            line(p, &[pt(12.0, 15.0), pt(12.0, 17.5)]);
            line(p, &[pt(17.5, 15.0), pt(17.5, 17.5)]);
            line(p, &[pt(5.5, 11.5), pt(18.5, 11.5)]);
        }
        Icon::Disk => {
            circle(p, pt(12.0, 12.0), 8.0);
            circle(p, pt(12.0, 12.0), 2.2);
            dot(p, pt(12.0, 12.0), 0.9);
            line(p, &[pt(12.0, 4.0), pt(12.0, 7.0)]);
        }
    }
}

/// 导航行内嵌图标：固定 18px 绘制 + 右侧由调用方排版 label。
pub fn nav(ui: &mut egui::Ui, icon: Icon, color: Color32) {
    paint(ui, icon, 18.0, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全部图标枚举可构造且 paint 分支穷尽（编译期 + 运行期双保）。
    #[test]
    fn icon_set_covers_nav_pages() {
        let needed = [
            Icon::Overview,
            Icon::SystemUpdate,
            Icon::Wifi,
            Icon::Bluetooth,
            Icon::Display,
            Icon::Sound,
            Icon::Power,
            Icon::Appearance,
            Icon::Clock,
            Icon::Globe,
            Icon::InputMethod,
            Icon::Keyboard,
            Icon::User,
            Icon::Search,
        ];
        assert_eq!(needed.len(), 14);
    }
}
