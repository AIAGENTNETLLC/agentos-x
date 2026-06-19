//! 剪贴板数据模型（E-1·跨平台·零图形依赖）
//!
//! 语义对标 wl-clipboard（Wayland 剪贴板）：一个进程内共享缓冲，支持 copy/paste，
//! 跨窗口可见。AgentOS X 是自研 DRM+wgpu 栈（非 X/Wayland），没有外部 compositor 的
//! wl_data_device，故剪贴板在 compositor 进程内自实现——本模块就是那个内存缓冲。
//!
//! wl-clipboard 有两条独立选区：
//!   - Clipboard（常规剪贴板·Ctrl+C/Ctrl+V）
//!   - Primary（主选区·选中即复制·中键粘贴·X11/Wayland 传统）
//! 本模型两条都建，compositor 的复制/粘贴快捷键路由到 Clipboard，鼠标选中路由到 Primary。
//!
//! 学既有纯数据模型纪律：无 cfg 门、无 IO、无图形依赖，跨平台 test 可过。
//! compositor（shell.rs）持一个 Clipboard 实例，输入层 Ctrl+C → set，Ctrl+V → get。

// ─── 剪贴板内容 ───────────────────────────────────────────────────────────

/// 剪贴板承载的数据（首版仅 UTF-8 文本·wl-clipboard 的 text/plain;charset=utf-8）。
///
/// 预留 enum 形态：将来扩图片 / 富文本 mime 时加变体，compositor 按变体选渲染/落盘路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardData {
    /// 纯文本（最常用·对话框 / 输入框互拷·消息气泡复制）。
    Text(String),
    /// 图片（**架构留口·本轮不产生**）：将来截图 / 复制图片 / 粘贴图片走这。
    /// 存解码后 RGBA 像素 + 尺寸（compositor 直接可渲染 / 落盘编码）。
    Image { width: u32, height: u32, rgba: Vec<u8> },
    /// 文件引用（**架构留口·本轮不产生**）：将来文件管理器复制文件走这（路径列表）。
    Files(Vec<String>),
}

/// 剪贴板内容种类（UI 据此决定可否粘贴到某目标 / 右键菜单项可用性）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardKind {
    Text,
    Image,
    Files,
}

impl ClipboardData {
    /// 取文本投影（非文本变体返回 None）。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            ClipboardData::Text(s) => Some(s),
            _ => None,
        }
    }

    /// 内容种类（UI / 粘贴目标类型协商用）。
    pub fn kind(&self) -> ClipboardKind {
        match self {
            ClipboardData::Text(_) => ClipboardKind::Text,
            ClipboardData::Image { .. } => ClipboardKind::Image,
            ClipboardData::Files(_) => ClipboardKind::Files,
        }
    }
}

/// 选区种类（wl-clipboard 双选区语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// 常规剪贴板（Ctrl+C / Ctrl+V）。
    Clipboard,
    /// 主选区（选中即复制 / 中键粘贴）。
    Primary,
}

// ─── 剪贴板 ───────────────────────────────────────────────────────────────

/// 进程内剪贴板（两条独立选区缓冲）。
///
/// compositor 单线程持有；copy = set(sel, data)，paste = get(sel)。空缓冲 get 返回 None
/// （粘贴无内容 = 静默无操作·不插入空串）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Clipboard {
    clipboard: Option<ClipboardData>,
    primary: Option<ClipboardData>,
    /// 单调递增的修改计数（每次 set 自增·UI 可据此判断是否需刷新「剪贴板有内容」指示）。
    serial: u64,
}

impl Clipboard {
    pub fn new() -> Self {
        Self::default()
    }

    /// 写入选区（copy）。serial 自增。
    pub fn set(&mut self, sel: Selection, data: ClipboardData) {
        match sel {
            Selection::Clipboard => self.clipboard = Some(data),
            Selection::Primary => self.primary = Some(data),
        }
        self.serial += 1;
    }

    /// 便捷：写入常规剪贴板的文本（Ctrl+C 路径）。
    pub fn copy_text(&mut self, text: impl Into<String>) {
        self.set(Selection::Clipboard, ClipboardData::Text(text.into()));
    }

    /// 便捷：写入主选区文本（鼠标选中路径）。
    pub fn set_primary_text(&mut self, text: impl Into<String>) {
        self.set(Selection::Primary, ClipboardData::Text(text.into()));
    }

    /// 读取选区（paste）。空 → None。
    pub fn get(&self, sel: Selection) -> Option<&ClipboardData> {
        match sel {
            Selection::Clipboard => self.clipboard.as_ref(),
            Selection::Primary => self.primary.as_ref(),
        }
    }

    /// 便捷：读取常规剪贴板文本（Ctrl+V 路径·空或非文本 → None）。
    pub fn paste_text(&self) -> Option<&str> {
        self.get(Selection::Clipboard).and_then(|d| d.as_text())
    }

    /// 便捷：读取主选区文本（中键粘贴路径）。
    pub fn primary_text(&self) -> Option<&str> {
        self.get(Selection::Primary).and_then(|d| d.as_text())
    }

    /// 当前修改序号（UI 刷新判定用）。
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// 清空指定选区（serial 不变·清空非「新内容」）。
    pub fn clear(&mut self, sel: Selection) {
        match sel {
            Selection::Clipboard => self.clipboard = None,
            Selection::Primary => self.primary = None,
        }
    }

    /// 常规剪贴板是否有内容（UI「可粘贴」态指示）。
    pub fn has_clipboard(&self) -> bool {
        self.clipboard.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_paste_roundtrip() {
        let mut c = Clipboard::new();
        assert_eq!(c.paste_text(), None); // 空剪贴板
        c.copy_text("你好，AgentOS");
        assert_eq!(c.paste_text(), Some("你好，AgentOS"));
        assert!(c.has_clipboard());
    }

    #[test]
    fn clipboard_and_primary_are_independent() {
        let mut c = Clipboard::new();
        c.copy_text("剪贴板");
        c.set_primary_text("主选区");
        assert_eq!(c.paste_text(), Some("剪贴板"));
        assert_eq!(c.primary_text(), Some("主选区"));
    }

    #[test]
    fn serial_increments_on_each_set() {
        let mut c = Clipboard::new();
        assert_eq!(c.serial(), 0);
        c.copy_text("a");
        assert_eq!(c.serial(), 1);
        c.set_primary_text("b");
        assert_eq!(c.serial(), 2);
    }

    #[test]
    fn clear_empties_selection_without_bumping_serial() {
        let mut c = Clipboard::new();
        c.copy_text("x");
        let s = c.serial();
        c.clear(Selection::Clipboard);
        assert_eq!(c.paste_text(), None);
        assert!(!c.has_clipboard());
        assert_eq!(c.serial(), s); // 清空不算新内容
    }

    #[test]
    fn overwrite_latest_wins() {
        let mut c = Clipboard::new();
        c.copy_text("first");
        c.copy_text("second");
        assert_eq!(c.paste_text(), Some("second"));
    }
}
