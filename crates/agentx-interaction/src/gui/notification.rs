//! 桌面通知数据模型（E-2·跨平台·零图形依赖）
//!
//! 语义对标 libnotify / org.freedesktop.Notifications（D-Bus 桌面通知规范）：
//! 应用 / agent 投递通知 → compositor 在屏幕角落弹气泡 → 到期或被关闭后消失。
//! AgentOS X 自研栈无 dbus notification daemon，由 compositor 进程内实现通知队列 + 气泡渲染。
//!
//! 本模块只含队列数据模型 + 过期/堆叠布局纯逻辑（无 cfg 门、无 IO、无图形依赖），
//! 气泡 vello 渲染在 notification_ui（Linux-only·将来）或直接在 shell compositor 帧内画。
//!
//! agent 主动性场景（agent-first）：agent 完成一个后台任务 / 需要机主注意时主动弹通知，
//! 机主不在对话窗也能看到——这正是 agent 一等公民的体现。

// ─── 通知紧急度 ───────────────────────────────────────────────────────────

/// 通知紧急度（对标 freedesktop urgency：low/normal/critical）。
///
/// critical 不自动过期（必须机主显式关闭），其余按 timeout 自动消失。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    /// 低优先（如「后台同步完成」·短超时）。
    Low,
    /// 普通（默认·中等超时）。
    Normal,
    /// 紧急（如「高风险动作待批准」·不自动消失·留待机主处理）。
    Critical,
}

impl Urgency {
    /// 默认自动消失毫秒数（Critical 返回 None = 永不自动过期）。
    pub fn default_timeout_ms(self) -> Option<u64> {
        match self {
            Urgency::Low => Some(3_000),
            Urgency::Normal => Some(5_000),
            Urgency::Critical => None,
        }
    }
}

// ─── 单条通知 ─────────────────────────────────────────────────────────────

/// 一条通知（句柄 id + 标题 + 正文 + 紧急度 + 创建时刻毫秒 + 超时）。
///
/// `created_at_ms` / `timeout_ms` 用毫秒时间戳口径（compositor 用单调时钟喂入·
/// 本模型不取系统时间·保持纯函数可测）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: NotificationId,
    pub title: String,
    pub body: String,
    pub urgency: Urgency,
    /// 投递时刻（毫秒·单调时钟·由 compositor 喂入）。
    pub created_at_ms: u64,
    /// 自动过期毫秒数（None = 不自动过期·Critical 或显式设永久）。
    pub timeout_ms: Option<u64>,
}

impl Notification {
    /// 给定「当前时刻」判断是否已过期（Critical/无 timeout 恒不过期）。
    pub fn is_expired(&self, now_ms: u64) -> bool {
        match self.timeout_ms {
            Some(t) => now_ms.saturating_sub(self.created_at_ms) >= t,
            None => false,
        }
    }
}

/// 通知稳定句柄（单调递增）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NotificationId(pub u64);

// ─── 通知中心（队列）──────────────────────────────────────────────────────

/// 通知队列（活跃通知 + id 分配）。
///
/// compositor 每帧调 `expire(now_ms)` 清理到期通知，调 `visible_stack()` 取要画的
/// 气泡（含堆叠布局矩形）。投递走 `post`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationCenter {
    active: Vec<Notification>,
    next_id: u64,
    /// 同屏最多显示气泡数（超出的留队列但不画·靠前的过期后递补）。
    max_visible: usize,
}

impl NotificationCenter {
    pub fn new() -> Self {
        Self {
            active: Vec::new(),
            next_id: 1,
            max_visible: 4,
        }
    }

    /// 投递一条通知（用紧急度默认超时·返回 id）。
    pub fn post(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        urgency: Urgency,
        now_ms: u64,
    ) -> NotificationId {
        let id = NotificationId(self.next_id);
        self.next_id += 1;
        self.active.push(Notification {
            id,
            title: title.into(),
            body: body.into(),
            urgency,
            created_at_ms: now_ms,
            timeout_ms: urgency.default_timeout_ms(),
        });
        id
    }

    /// 机主显式关闭一条通知（点气泡关闭按钮）。返回是否真移除。
    pub fn dismiss(&mut self, id: NotificationId) -> bool {
        let before = self.active.len();
        self.active.retain(|n| n.id != id);
        self.active.len() != before
    }

    /// 清理到期通知（compositor 每帧调·返回被清掉的条数）。
    pub fn expire(&mut self, now_ms: u64) -> usize {
        let before = self.active.len();
        self.active.retain(|n| !n.is_expired(now_ms));
        before - self.active.len()
    }

    /// 当前活跃通知数（含未显示的排队项）。
    pub fn len(&self) -> usize {
        self.active.len()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    /// 取要渲染的气泡（最多 max_visible 条·最新在前·含右上角堆叠矩形）。
    ///
    /// 气泡从屏幕右上角往下堆叠。`screen_w` 用于右对齐，`bubble_w/bubble_h/gap` 是
    /// 气泡尺寸与间距（逻辑像素）。返回 (通知引用, 矩形)。
    pub fn visible_stack(
        &self,
        screen_w: f64,
        bubble_w: f64,
        bubble_h: f64,
        gap: f64,
        top_margin: f64,
    ) -> Vec<(&Notification, super::window::Rect)> {
        let right_margin = 24.0;
        let x = screen_w - bubble_w - right_margin;
        self.active
            .iter()
            .rev() // 最新在最上
            .take(self.max_visible)
            .enumerate()
            .map(|(i, n)| {
                let y = top_margin + (bubble_h + gap) * i as f64;
                (n, super::window::Rect::new(x, y, bubble_w, bubble_h))
            })
            .collect()
    }

    /// 命中测试：给定坐标返回命中的气泡 id（点气泡 = 关闭·或将来点动作区）。
    pub fn hit(
        &self,
        px: f64,
        py: f64,
        screen_w: f64,
        bubble_w: f64,
        bubble_h: f64,
        gap: f64,
        top_margin: f64,
    ) -> Option<NotificationId> {
        self.visible_stack(screen_w, bubble_w, bubble_h, gap, top_margin)
            .into_iter()
            .find(|(_, r)| r.contains(px, py))
            .map(|(n, _)| n.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_assigns_ids_and_default_timeout() {
        let mut c = NotificationCenter::new();
        let id = c.post("标题", "正文", Urgency::Normal, 1000);
        assert_eq!(id, NotificationId(1));
        assert_eq!(c.len(), 1);
        assert_eq!(c.active[0].timeout_ms, Some(5_000));
    }

    #[test]
    fn critical_never_expires() {
        let mut c = NotificationCenter::new();
        c.post("待批准", "高风险动作", Urgency::Critical, 0);
        // 远超任何普通超时·仍不过期
        assert_eq!(c.expire(1_000_000), 0);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn normal_expires_after_timeout() {
        let mut c = NotificationCenter::new();
        c.post("同步完成", "", Urgency::Normal, 1000);
        assert_eq!(c.expire(1000 + 4999), 0); // 还没到
        assert_eq!(c.expire(1000 + 5000), 1); // 到点清掉
        assert!(c.is_empty());
    }

    #[test]
    fn dismiss_removes_specific() {
        let mut c = NotificationCenter::new();
        let a = c.post("A", "", Urgency::Normal, 0);
        let _b = c.post("B", "", Urgency::Normal, 0);
        assert!(c.dismiss(a));
        assert_eq!(c.len(), 1);
        assert!(!c.dismiss(a)); // 已不存在
    }

    #[test]
    fn visible_stack_newest_on_top_right_aligned() {
        let mut c = NotificationCenter::new();
        c.post("旧", "", Urgency::Normal, 0);
        c.post("新", "", Urgency::Normal, 0);
        let stack = c.visible_stack(1920.0, 360.0, 80.0, 12.0, 24.0);
        assert_eq!(stack.len(), 2);
        // 最新「新」在第一个（最上）
        assert_eq!(stack[0].0.title, "新");
        // 右对齐
        assert_eq!(stack[0].1.x, 1920.0 - 360.0 - 24.0);
        assert_eq!(stack[0].1.y, 24.0);
        // 第二个往下堆叠
        assert_eq!(stack[1].1.y, 24.0 + 80.0 + 12.0);
    }

    #[test]
    fn max_visible_caps_rendered_bubbles() {
        let mut c = NotificationCenter::new();
        for i in 0..10 {
            c.post(format!("N{i}"), "", Urgency::Normal, 0);
        }
        let stack = c.visible_stack(1920.0, 360.0, 80.0, 12.0, 24.0);
        assert_eq!(stack.len(), 4); // max_visible
        assert_eq!(c.len(), 10); // 队列仍全在
    }

    #[test]
    fn hit_returns_clicked_bubble() {
        let mut c = NotificationCenter::new();
        let id = c.post("点我", "", Urgency::Normal, 0);
        // 第一个气泡 (x=1536,y=24,360x80)
        let hit = c.hit(1600.0, 50.0, 1920.0, 360.0, 80.0, 12.0, 24.0);
        assert_eq!(hit, Some(id));
        // 空白区
        assert_eq!(c.hit(10.0, 10.0, 1920.0, 360.0, 80.0, 12.0, 24.0), None);
    }
}
