//! 右键上下文菜单（复制 / 剪切 / 粘贴 / 全选）—— 成熟 GUI 标配。
//!
//! 全模式可用（对话 / 首配字段 / 只读文本面）：右键弹出，菜单项按当前编辑器/选区/剪贴板
//! 状态启用或置灰。本模块只管「菜单的数据模型 + 命中 + 渲染」，动作执行（对哪个编辑器
//! copy/cut/paste/select_all）由 shell 层按当前焦点路由。
//!
//! 纯渲染 + 几何·无 IO·无 cfg 门。

use vello::{
    kurbo::{Affine, Rect, RoundedRect},
    peniko::{Color, Fill},
    Scene,
};

use super::text::{TextRenderer, TEXT_MUTED, TEXT_PRIMARY};

/// 菜单动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Copy,
    Cut,
    Paste,
    SelectAll,
}

/// 单个菜单项（enabled=false → 置灰不可点）。
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub action: MenuAction,
    pub label: String,
    pub enabled: bool,
}

/// 上下文菜单（左上角锚点 x/y + 菜单项）。
#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub x: f64,
    pub y: f64,
    pub items: Vec<MenuItem>,
}

impl ContextMenu {
    pub const W: f64 = 150.0;
    const ITEM_H: f64 = 32.0;
    const PAD: f64 = 6.0;

    /// 标准四项菜单（按当前编辑器状态决定可用性）。
    /// `has_selection` 决定复制/剪切；`can_paste` 决定粘贴；`has_text` 决定全选。
    pub fn standard(
        x: f64,
        y: f64,
        has_selection: bool,
        can_paste: bool,
        has_text: bool,
    ) -> Self {
        ContextMenu {
            x,
            y,
            items: vec![
                MenuItem { action: MenuAction::Copy, label: "复制".into(), enabled: has_selection },
                MenuItem { action: MenuAction::Cut, label: "剪切".into(), enabled: has_selection },
                MenuItem { action: MenuAction::Paste, label: "粘贴".into(), enabled: can_paste },
                MenuItem { action: MenuAction::SelectAll, label: "全选".into(), enabled: has_text },
            ],
        }
    }

    /// 只读文本（消息气泡 / 只读值）右键菜单：仅「复制」（复制整条文本）。
    pub fn bubble_copy(x: f64, y: f64) -> Self {
        ContextMenu {
            x,
            y,
            items: vec![MenuItem {
                action: MenuAction::Copy,
                label: "复制".into(),
                enabled: true,
            }],
        }
    }

    pub fn height(&self) -> f64 {
        Self::PAD * 2.0 + self.items.len() as f64 * Self::ITEM_H
    }

    /// 菜单整体矩形（点击此外关闭菜单）。
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + Self::W && py >= self.y && py <= self.y + self.height()
    }

    /// 命中某项的下标（含置灰项·用于 hover 高亮）。
    pub fn hit_index(&self, px: f64, py: f64) -> Option<usize> {
        if px < self.x || px > self.x + Self::W {
            return None;
        }
        let top = self.y + Self::PAD;
        for i in 0..self.items.len() {
            let iy0 = top + i as f64 * Self::ITEM_H;
            if py >= iy0 && py < iy0 + Self::ITEM_H {
                return Some(i);
            }
        }
        None
    }

    /// 命中并返回可点的动作（置灰项返回 None）。
    pub fn hit_action(&self, px: f64, py: f64) -> Option<MenuAction> {
        let i = self.hit_index(px, py)?;
        let it = &self.items[i];
        if it.enabled {
            Some(it.action)
        } else {
            None
        }
    }

    /// 渲染（白底圆角 + 软阴影 + 项·hover 蓝高亮·置灰项灰字）。
    pub fn draw(&self, scene: &mut Scene, text: &mut TextRenderer, hover: Option<usize>) {
        let w = Self::W;
        let h = self.height();
        let card_white = Color::from_rgba8(255, 255, 255, 255);
        let border = Color::from_rgba8(209, 209, 214, 255);
        let accent = Color::from_rgba8(0, 122, 255, 255);
        let text_white = Color::from_rgba8(255, 255, 255, 255);

        // 软阴影
        scene.draw_blurred_rounded_rect(
            Affine::IDENTITY,
            Rect::new(self.x, self.y + 3.0, self.x + w, self.y + h + 3.0),
            Color::from_rgba8(0, 0, 0, 55),
            8.0,
            12.0,
        );
        // 白底
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            card_white,
            None,
            &RoundedRect::new(self.x, self.y, self.x + w, self.y + h, 8.0),
        );
        scene.stroke(
            &vello::kurbo::Stroke::new(1.0),
            Affine::IDENTITY,
            border,
            None,
            &RoundedRect::new(self.x, self.y, self.x + w, self.y + h, 8.0),
        );

        let top = self.y + Self::PAD;
        for (i, it) in self.items.iter().enumerate() {
            let iy0 = top + i as f64 * Self::ITEM_H;
            let is_hover = hover == Some(i) && it.enabled;
            if is_hover {
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    accent,
                    None,
                    &RoundedRect::new(
                        self.x + 4.0,
                        iy0 + 2.0,
                        self.x + w - 4.0,
                        iy0 + Self::ITEM_H - 2.0,
                        6.0,
                    ),
                );
            }
            let color = if !it.enabled {
                TEXT_MUTED
            } else if is_hover {
                text_white
            } else {
                TEXT_PRIMARY
            };
            text.draw_text(scene, &it.label, self.x + 14.0, iy0 + 8.0, 14.0, color);
        }
    }
}
