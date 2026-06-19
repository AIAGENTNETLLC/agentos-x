//! 文本输入域编辑层（光标 / 选区 / 鼠标命中 / 复制粘贴 / 快捷键）。
//!
//! 成熟方案铁律：**不手搓选区/光标/grapheme 逻辑**——直接用项目已依赖的 cosmic-text 的
//! `Editor`（fcitx5/COSMIC 桌面同款文本引擎）承载单行输入。它处理：
//!   - shaping 感知的鼠标命中（点击像素 → 光标字符位置·Action::Click/Drag）
//!   - 光标移动 / 词跳 / 行首尾（Action::Motion(Motion::Left/Right/Home/End/LeftWord/RightWord/…)）
//!   - 选区（Selection::Normal + 移动光标扩展·Shift+方向 / 拖选）
//!   - grapheme 安全的插入/退格/删除（Action::Insert/Backspace/Delete·选区存在则替换/删除）
//!   - 选区文本复制（copy_selection）
//!
//! 剪贴板由调用方（shell AppData）持一个进程内 String——AgentOS X 是单应用对话 OS，
//! 无跨应用复制需求。本模块只产出/接收选区文本，不持剪贴板。
//!
//! 跨平台（cosmic-text 本身跨平台）：本文件可在 mac 上 `cargo test` 验证 API 用法。

use cosmic_text::{
    Action, Attrs, Buffer, Cursor, Edit, Editor, Family, FontSystem, Metrics, Motion, Selection,
    Shaping,
};

/// 单行文本输入域：cosmic-text Editor 承载光标/选区/编辑/命中（成熟引擎）。
///
/// 持 `Editor<'static>`（内部 owned Buffer）。所有编辑动作经 cosmic-text Action，
/// 需要 `&mut FontSystem`（由 TextRenderer 暴露 `font_system_mut()` 注入）。
pub struct TextField {
    editor: Editor<'static>,
    size: f32,
    /// 排版宽度（像素·用于命中坐标换算·None=不限宽单行）。
    width: Option<f32>,
}

impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField").field("size", &self.size).finish()
    }
}

impl TextField {
    /// 新建空输入域（字号 size）。`width` = 输入框可视宽度（用于命中/换行·单行传输入条宽）。
    pub fn new(font_system: &mut FontSystem, size: f32, width: Option<f32>) -> Self {
        let metrics = Metrics::new(size, size * 1.2);
        let mut buffer = Buffer::new(font_system, metrics);
        {
            let mut b = buffer.borrow_with(font_system);
            b.set_size(width, None);
            b.set_text("", &Self::attrs(), Shaping::Advanced, None);
        }
        let editor = Editor::new(buffer);
        let mut me = Self { editor, size, width };
        me.editor.borrow_with(font_system).shape_as_needed(false);
        me
    }

    fn attrs() -> Attrs<'static> {
        // 与 text.rs::layout_text 一致：SansSerif·常规字重（cosmic-text 默认 Weight::NORMAL）。
        Attrs::new().family(Family::SansSerif)
    }

    /// 用给定文本重置内容（切换焦点字段 / 外部赋值时调）。光标置于末尾·清选区。
    pub fn set_text(&mut self, font_system: &mut FontSystem, text: &str) {
        {
            let mut b = self.editor.borrow_with(font_system);
            b.with_buffer_mut(|buf| {
                buf.set_text(text, &Self::attrs(), Shaping::Advanced, None);
            });
        }
        self.editor.set_selection(Selection::None);
        // 光标移到缓冲末尾。
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Motion(Motion::BufferEnd));
        b.shape_as_needed(false);
    }

    /// 取出当前全文（单行：拼接所有行·正常单行即一行）。
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.editor.with_buffer(|buf| {
            for (i, line) in buf.lines.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str(line.text());
            }
        });
        out
    }

    /// 是否有选区。
    pub fn has_selection(&self) -> bool {
        !matches!(self.editor.selection(), Selection::None)
    }

    fn ensure_selection_anchor(&mut self) {
        // 扩展选区前：若无选区，以当前光标为锚点起选。
        if matches!(self.editor.selection(), Selection::None) {
            self.editor.set_selection(Selection::Normal(self.editor.cursor()));
        }
    }

    /// 插入一个字符（选区存在则替换）。
    pub fn insert_char(&mut self, font_system: &mut FontSystem, c: char) {
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Insert(c));
        b.shape_as_needed(false);
    }

    /// 在光标处插入字符串（IME 上屏 / 粘贴用·选区存在则替换）。
    pub fn insert_str(&mut self, font_system: &mut FontSystem, s: &str) {
        {
            let mut b = self.editor.borrow_with(font_system);
            b.insert_string(s, None);
        }
        let mut b = self.editor.borrow_with(font_system);
        b.shape_as_needed(false);
    }

    /// 退格（选区存在删选区·否则删光标前一字符·grapheme 安全）。
    pub fn backspace(&mut self, font_system: &mut FontSystem) {
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Backspace);
        b.shape_as_needed(false);
    }

    /// 删除（选区存在删选区·否则删光标后一字符）。
    pub fn delete(&mut self, font_system: &mut FontSystem) {
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Delete);
        b.shape_as_needed(false);
    }

    /// 光标移动。`select=true` 扩展选区（Shift+方向）·false 清选区后移动。
    pub fn motion(&mut self, font_system: &mut FontSystem, motion: Motion, select: bool) {
        if select {
            self.ensure_selection_anchor();
        } else {
            self.editor.set_selection(Selection::None);
        }
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Motion(motion));
        b.shape_as_needed(false);
    }

    /// 光标左移（select=Shift 扩选）。
    pub fn left(&mut self, font_system: &mut FontSystem, select: bool) {
        self.motion(font_system, Motion::Left, select);
    }
    /// 光标右移。
    pub fn right(&mut self, font_system: &mut FontSystem, select: bool) {
        self.motion(font_system, Motion::Right, select);
    }
    /// 光标到行首（Home）。
    pub fn home(&mut self, font_system: &mut FontSystem, select: bool) {
        self.motion(font_system, Motion::Home, select);
    }
    /// 光标到行尾（End）。
    pub fn end(&mut self, font_system: &mut FontSystem, select: bool) {
        self.motion(font_system, Motion::End, select);
    }

    /// 全选（Ctrl+A）：锚点置缓冲首·光标移到缓冲末。
    pub fn select_all(&mut self, font_system: &mut FontSystem) {
        self.editor.set_selection(Selection::Normal(Cursor::new(0, 0)));
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Motion(Motion::BufferEnd));
        b.shape_as_needed(false);
    }

    /// 鼠标按下：光标定位到点击像素（清选区·起新选锚）。`x,y` 相对输入框文本左上角。
    pub fn click(&mut self, font_system: &mut FontSystem, x: i32, y: i32) {
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Click { x, y });
        b.shape_as_needed(false);
    }

    /// 鼠标拖动：扩展选区到拖动像素。
    pub fn drag(&mut self, font_system: &mut FontSystem, x: i32, y: i32) {
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::Drag { x, y });
        b.shape_as_needed(false);
    }

    /// 双击：选中光标处的词。
    pub fn double_click(&mut self, font_system: &mut FontSystem, x: i32, y: i32) {
        let mut b = self.editor.borrow_with(font_system);
        b.action(Action::DoubleClick { x, y });
        b.shape_as_needed(false);
    }

    /// 复制选区文本（无选区返回 None）。
    pub fn copy(&self) -> Option<String> {
        self.editor.copy_selection()
    }

    /// 剪切：复制选区文本并删除选区（无选区返回 None·不动）。
    pub fn cut(&mut self, font_system: &mut FontSystem) -> Option<String> {
        let s = self.editor.copy_selection();
        if s.is_some() {
            let mut b = self.editor.borrow_with(font_system);
            b.action(Action::Delete); // 选区存在 → 删选区
            b.shape_as_needed(false);
        }
        s
    }

    /// 粘贴：在光标处插入（选区存在则替换）。
    pub fn paste(&mut self, font_system: &mut FontSystem, s: &str) {
        self.insert_str(font_system, s);
    }

    /// 清选区（Esc / 失焦）。
    pub fn clear_selection(&mut self) {
        self.editor.set_selection(Selection::None);
    }

    /// 当前光标像素位置（相对文本左上角·(x, y_top)）。用于画 caret。
    /// 返回 None = 无布局（空内容也应有一个 0 位光标·cosmic-text 多数返回 Some）。
    pub fn caret_xy(&self) -> Option<(f32, f32)> {
        self.editor.cursor_position().map(|(x, y)| (x as f32, y as f32))
    }

    /// 字号（caret 高度用）。
    pub fn size(&self) -> f32 {
        self.size
    }

    /// 选区在「单行」上的像素 x 区间 [x0, x1]（用于画选区高亮）。无选区返回 None。
    ///
    /// 单行输入：取选区两端 Cursor 的 x 像素（经 layout_runs 映射 byte index → x），
    /// 返回 min/max。多行场景本函数只处理首行（输入框单行足够）。
    pub fn selection_x_range(&self) -> Option<(f32, f32)> {
        // 用 cosmic-text 官方 API：selection_bounds() 取选区两端规范化 Cursor，
        // 再用 LayoutRun::cursor_position(&Cursor) 把每端映射到行内像素 x
        // （与 caret 同款官方映射·替代之前手算 glyph 偏移的 cursor_x——后者 a≈b 误返 None，
        //  导致复制能用但选区高亮画不出来）。单行输入：两端同在 line 0。
        let (start, end) = self.editor.selection_bounds()?;
        let mut a: Option<f32> = None;
        let mut b: Option<f32> = None;
        self.editor.with_buffer(|buf| {
            for run in buf.layout_runs() {
                if run.line_i == start.line {
                    if let Some(x) = run.cursor_position(&start) {
                        a = Some(x);
                    }
                }
                if run.line_i == end.line {
                    if let Some(x) = run.cursor_position(&end) {
                        b = Some(x);
                    }
                }
            }
        });
        let (a, b) = (a?, b?);
        if (a - b).abs() < 0.5 {
            return None;
        }
        Some((a.min(b), a.max(b)))
    }

    /// 光标字符下标（脱敏字段按显示串=星号定位光标用·单行：byte index→字符数）。
    pub fn cursor_char_index(&self) -> usize {
        let c = self.editor.cursor();
        let s = self.text();
        s.get(..c.index)
            .map(|p| p.chars().count())
            .unwrap_or_else(|| s.chars().count())
    }

    /// 选区字符下标区间 [start,end]（脱敏字段在显示串上画选区用）。无选区返回 None。
    pub fn selection_char_range(&self) -> Option<(usize, usize)> {
        let (start, end) = self.editor.selection_bounds()?;
        if start == end {
            return None;
        }
        let s = self.text();
        let to_chars = |byte: usize| s.get(..byte).map(|p| p.chars().count()).unwrap_or(0);
        let a = to_chars(start.index);
        let b = to_chars(end.index);
        Some((a.min(b), a.max(b)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::FontSystem;

    fn fs() -> FontSystem {
        // 空 fontdb（不扫描系统字体·测 API 行为不依赖具体字形）。
        FontSystem::new_with_fonts(std::iter::empty())
    }

    #[test]
    fn insert_and_text() {
        let mut f = fs();
        let mut tf = TextField::new(&mut f, 16.0, Some(400.0));
        for c in "hello".chars() {
            tf.insert_char(&mut f, c);
        }
        assert_eq!(tf.text(), "hello");
    }

    #[test]
    fn insert_str_and_backspace() {
        let mut f = fs();
        let mut tf = TextField::new(&mut f, 16.0, Some(400.0));
        tf.insert_str(&mut f, "sk-abc123");
        assert_eq!(tf.text(), "sk-abc123");
        tf.backspace(&mut f);
        assert_eq!(tf.text(), "sk-abc12");
    }

    #[test]
    fn cjk_insert() {
        let mut f = fs();
        let mut tf = TextField::new(&mut f, 16.0, Some(400.0));
        tf.insert_str(&mut f, "配置模型");
        assert_eq!(tf.text(), "配置模型");
        // 退格删一个汉字（grapheme 安全）
        tf.backspace(&mut f);
        assert_eq!(tf.text(), "配置模");
    }

    #[test]
    fn select_all_copy_cut() {
        let mut f = fs();
        let mut tf = TextField::new(&mut f, 16.0, Some(400.0));
        tf.insert_str(&mut f, "hello");
        tf.select_all(&mut f);
        assert!(tf.has_selection());
        assert_eq!(tf.copy().as_deref(), Some("hello"));
        let cut = tf.cut(&mut f);
        assert_eq!(cut.as_deref(), Some("hello"));
        assert_eq!(tf.text(), "");
    }

    #[test]
    fn paste_replaces_selection() {
        let mut f = fs();
        let mut tf = TextField::new(&mut f, 16.0, Some(400.0));
        tf.insert_str(&mut f, "hello");
        tf.select_all(&mut f);
        tf.paste(&mut f, "world");
        assert_eq!(tf.text(), "world");
    }

    #[test]
    fn set_text_resets() {
        let mut f = fs();
        let mut tf = TextField::new(&mut f, 16.0, Some(400.0));
        tf.insert_str(&mut f, "old");
        tf.set_text(&mut f, "https://api.deepseek.com/v1");
        assert_eq!(tf.text(), "https://api.deepseek.com/v1");
    }
}
