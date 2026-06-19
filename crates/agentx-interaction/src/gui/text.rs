//! AgentX OS 文字渲染层（WP-1B · Linux-only，整文件由 mod.rs cfg(target_os="linux") 门控）
//!
//! 集成路径（两层分工）：
//!   1. `cosmic_text`（0.19）负责 shaping + layout：
//!      FontSystem 加载嵌入字体（include_bytes!）→ Buffer 布局 → `LayoutRun` 迭代 →
//!      LayoutGlyph 携带 `(font_id, glyph_id, font_size, x_offset, y_offset)`。
//!   2. `vello` 0.9 负责 GPU 栅格化：
//!      从 FontSystem 取原始字体字节 → 构造 `peniko::FontData` →
//!      `scene.draw_glyphs(&font_data).font_size().transform().brush().draw(Fill, glyphs)` 。
//!
//! 字体策略（Mac 对标·kent 钉死）：
//!   - Inter Regular/SemiBold（SIL OFL·rsms/inter v4.1）：Latin 主字体——SF Pro 的公认开源
//!     替身（SF Pro 授权仅限 Apple 平台·不可嵌入本产品）。sans-serif 默认族显式设为 Inter。
//!   - NotoSansSC Regular/Medium（SIL OFL·notofonts/noto-cjk）：简体中文 CJK（苹方替身）。
//!   - DejaVuSans Regular/Bold：保留注册仅作生僻符号兜底（fallback 网·不再是 Latin 主字体）。
//!   cosmic_text 按 fontdb fallback 路由：Latin→Inter，CJK→NotoSansSC，缺字→DejaVu，不出豆腐块。
//!   不依赖系统 fontconfig/X11，headless 宇环境下正常工作。

use std::sync::Arc;

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache};
// fontdb 由 cosmic_text 重新导出，可直接引用其类型
use cosmic_text::fontdb;
use vello::{
    Glyph,
    kurbo::Affine,
    peniko::{Blob, Color, Fill, FontData},
};

// 嵌入字体 0a/0b：Inter Regular(400)/SemiBold(600)（SIL OFL · Latin 主字体·SF Pro 开源替身）
// include_bytes! 路径相对于本源文件目录（src/gui/），assets 在 crate 根，故用 ../../assets/...
const EMBEDDED_FONT_BYTES_INTER: &[u8] =
    include_bytes!("../../assets/fonts/Inter-Regular.otf");
const EMBEDDED_FONT_BYTES_INTER_SEMIBOLD: &[u8] =
    include_bytes!("../../assets/fonts/Inter-SemiBold.otf");

// 嵌入字体 1：DejaVu Sans（Open Font License · 742KB · 生僻符号兜底·非 Latin 主字体）
const EMBEDDED_FONT_BYTES_DEJAVU: &[u8] =
    include_bytes!("../../assets/fonts/DejaVuSans.ttf");

// 嵌入字体 2：Noto Sans SC Regular（SIL Open Font License 1.1 · 7.9MB · 简体中文+日文+韩文 CJK）
// 来源：https://github.com/notofonts/noto-cjk · SubsetOTF/SC/NotoSansSC-Regular.otf
// cosmic_text fontdb 多字体注册后自动 fallback：Latin→DejaVu，CJK→NotoSansSC，不出豆腐块。
const EMBEDDED_FONT_BYTES_NOTO_SC: &[u8] =
    include_bytes!("../../assets/fonts/NotoSansSC-Regular.otf");

// 嵌入字体 3：DejaVu Sans Bold（Open Font License · 709KB · Latin 粗体·weight 700）
const EMBEDDED_FONT_BYTES_DEJAVU_BOLD: &[u8] =
    include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");

// 嵌入字体 4：Noto Sans SC Medium（SIL OFL 1.1 · 8.3MB · CJK 中字重·weight 500）
// 来源：https://github.com/notofonts/noto-cjk · SubsetOTF/SC/NotoSansSC-Medium.otf
// 请求 Semibold(700) 时 fontdb 就近匹配：Latin → DejaVu Bold(700)，CJK → 本字体(500)，
// 视觉上即 Mac 的标题/主按钮字重层级。
const EMBEDDED_FONT_BYTES_NOTO_SC_MEDIUM: &[u8] =
    include_bytes!("../../assets/fonts/NotoSansSC-Medium.otf");

// ─────────────────────────────────────────────────────────────────────────────
// 文本测量类型 — measure / draw_text_centered / draw_text_in_box 公共契约
// ─────────────────────────────────────────────────────────────────────────────

/// 文本测量结果（与 `draw_text` 走同一条 shaping 路径测出，保证测得宽高与画出一致）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMetrics {
    /// 外接框宽度（所有行 `line_w` 的最大值，像素）
    pub width: f64,
    /// 首行基线距外接框顶部的距离（像素）；基线 y = 外接框 top_y + ascent
    pub ascent: f64,
    /// 外接框总高度（各行行高之和；单行即 size*1.2，像素）
    pub line_height: f64,
}

/// 盒内水平对齐方式（`draw_text_in_box` 用）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HAlign {
    /// 左对齐，携带左内边距（像素）
    Left(f64),
    /// 水平居中
    Center,
    /// 右对齐，携带右内边距（像素）
    Right(f64),
}

/// 字重层级（Mac 风格：标题/主按钮 Semibold，正文/标签 Regular）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontWeight {
    /// 常规字重（weight 400·DejaVu Regular / NotoSC Regular）
    Regular,
    /// 半粗字重（请求 weight 600·Latin 精确命中 Inter SemiBold(600)，CJK 就近落 NotoSC Medium(500)）
    Semibold,
}

impl FontWeight {
    fn to_cosmic(self) -> cosmic_text::Weight {
        match self {
            FontWeight::Regular => cosmic_text::Weight::NORMAL,
            FontWeight::Semibold => cosmic_text::Weight(600),
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// TextRenderer — 持有 FontSystem / SwashCache，文字 shaping 缓存层
// ─────────────────────────────────────────────────────────────────────────────

/// 文字渲染器。
///
/// 持有 `cosmic_text::FontSystem`（字体发现 + shaping）和
/// `cosmic_text::SwashCache`（光栅化缓存，vello 路径暂不使用但保留备用）。
///
/// 每个应用（或 GuiShell）持有一个实例，不要频繁重建。
/// 字体在 `new()` 时从嵌入 bytes 注册，不依赖系统 fontconfig。
pub struct TextRenderer {
    font_system: FontSystem,
    /// SwashCache 保留备用（如需像素级 fallback 回读），目前主路径走 vello draw_glyphs。
    #[allow(dead_code)]
    swash_cache: SwashCache,
}

impl std::fmt::Debug for TextRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextRenderer").finish_non_exhaustive()
    }
}

impl TextRenderer {
    /// 构造渲染器，从嵌入 bytes 注册多语言字体（DejaVu Latin + Noto Sans SC CJK）。
    ///
    /// 不依赖系统 fontconfig/X11，headless 宇环境下正常工作。
    /// cosmic_text fontdb 按 Unicode 区间自动 fallback：Latin 走 DejaVu，CJK 走 NotoSansSC。
    pub fn new() -> Self {
        // 用空 FontSystem（不扫描系统字体，避免 headless 环境扫描失败）
        let mut font_system = FontSystem::new_with_fonts(std::iter::empty());

        // 注册字体 0：Inter Regular/SemiBold（Latin 主字体·SF Pro 开源替身）
        font_system
            .db_mut()
            .load_font_data(EMBEDDED_FONT_BYTES_INTER.to_vec());
        font_system
            .db_mut()
            .load_font_data(EMBEDDED_FONT_BYTES_INTER_SEMIBOLD.to_vec());

        // 注册字体 1：DejaVu Sans（生僻符号兜底）
        font_system
            .db_mut()
            .load_font_data(EMBEDDED_FONT_BYTES_DEJAVU.to_vec());

        // 注册字体 2：Noto Sans SC（简体中文/日文/韩文 CJK）
        font_system
            .db_mut()
            .load_font_data(EMBEDDED_FONT_BYTES_NOTO_SC.to_vec());

        // 注册字体 3/4：粗体层级（DejaVu Bold 700 + NotoSC Medium 500·Semibold 请求用）
        font_system
            .db_mut()
            .load_font_data(EMBEDDED_FONT_BYTES_DEJAVU_BOLD.to_vec());
        font_system
            .db_mut()
            .load_font_data(EMBEDDED_FONT_BYTES_NOTO_SC_MEDIUM.to_vec());

        // sans-serif 默认族显式指到 Inter——Family::SansSerif 的 Latin 解析确定性落 Inter，
        // 不靠注册顺序碰运气；CJK/缺字仍走 fontdb fallback（Noto → DejaVu）。
        font_system.db_mut().set_sans_serif_family("Inter");

        eprintln!(
            "[TextRenderer] 嵌入字体已注册（Inter Reg/SemiBold + NotoSansSC Reg/Medium + DejaVu 兜底），fontdb 字体数={}",
            font_system.db().len()
        );

        Self {
            font_system,
            swash_cache: SwashCache::new(),
        }
    }

    /// 暴露内部 `FontSystem` 可变引用，供文本编辑层（text_edit::TextField·cosmic-text Editor）
    /// 驱动编辑动作（Editor::action 需 &mut FontSystem）。与文字渲染共用同一字体系统，
    /// 保证输入框 shaping 与渲染一致。
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// 内部辅助：构建并完成 shaping/layout 的 Buffer。
    ///
    /// `measure` 与 `draw_text` 共用本路径，保证「测出的宽高」与「画出的宽高」严格一致：
    /// 同 `Metrics::new(size, size*1.2)`、同 `Attrs::new().family(Family::SansSerif)`、
    /// 同 `Shaping::Advanced`、同 `shape_until_scroll(false)`。任何一边单独改 shaping
    /// 参数都会导致测/画错位，必须改这里。
    ///
    /// `max_width`：`None` = 不限宽单行排版（既有行为）；`Some(w)` = cosmic-text Buffer
    /// 按宽度 w 自动换行（measure_wrapped / draw_text_wrapped 多行路径用）。
    fn layout_text(
        &mut self,
        text: &str,
        size: f32,
        weight: FontWeight,
        max_width: Option<f32>,
    ) -> Buffer {
        let line_height = size * 1.2;
        let metrics = Metrics::new(size, line_height);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);

        // 使用 SansSerif 通用 family（cosmic_text fontdb 按 Unicode 区间自动 fallback）：
        //   Latin/ASCII → DejaVu Sans；CJK 字符 → Noto Sans SC。
        // 不指定具体 family name 避免强绑单一字体，让 fontdb 按覆盖范围决策。
        // 字重经 Attrs 传入：Semibold 请求 600 → Latin Inter SemiBold(600) / CJK Medium(500) 就近匹配。
        let attrs = Attrs::new().family(Family::SansSerif).weight(weight.to_cosmic());

        {
            let mut borrow = buffer.borrow_with(&mut self.font_system);
            // 宽度 Some(w) 时 cosmic-text 自动按 w 换行；高度恒 None（不裁切，行数自然延伸）
            borrow.set_size(max_width, None);
            borrow.set_text(text, &attrs, Shaping::Advanced, None);
        }

        // shape_until_scroll 必须在 layout_runs 之前调用，否则 layout_runs 返回空
        // 参见 cosmic-text buffer.rs 第 864/1129 行注释
        buffer.shape_until_scroll(&mut self.font_system, false);

        buffer
    }

    /// 测量 `text` 在字号 `size` 下的外接框尺寸（不绘制）。
    ///
    /// shaping 路径与 `draw_text` 完全一致（共用 `layout_text`），保证测得的
    /// 宽/高与实际画出的严格相同，可放心用于居中与盒内布局计算。
    ///
    /// 取值口径（cosmic-text 0.19 `LayoutRun` 字段）：
    /// - `width`       = 所有行 `line_w` 的最大值
    /// - `ascent`      = 首行 `line_y - line_top`（基线偏移 − 行顶偏移）
    /// - `line_height` = 各行 `line_height` 之和（单行即 size*1.2）
    ///
    /// 空文本不产出 LayoutRun 时返回 width=0、ascent=0、line_height=size*1.2（名义单行高）。
    pub fn measure(&mut self, text: &str, size: f32) -> TextMetrics {
        self.measure_w(text, size, FontWeight::Regular)
    }

    /// 带字重版 `measure`（标题/按钮 Semibold 场景用）。
    pub fn measure_w(&mut self, text: &str, size: f32, weight: FontWeight) -> TextMetrics {
        let buffer = self.layout_text(text, size, weight, None);
        metrics_from_buffer(&buffer, size)
    }

    /// 限宽测量：`text` 在 `max_width` 像素内自动换行后的外接框尺寸（不绘制）。
    ///
    /// shaping 路径与 `draw_text_wrapped` 完全一致（共用 `layout_text` + Some(max_width)），
    /// 汇总口径与 `measure_w` 相同（见 `metrics_from_buffer`）：
    /// - `width`       = 各行 `line_w` 最大值（≤ max_width，含字形微溢出容差）
    /// - `ascent`      = 首行基线偏移
    /// - `line_height` = 各行行高之和（多行时 ≈ 行数 × size*1.2）
    ///
    /// 对话气泡等多行文本布局先用本方法测高，再以同参数 `draw_text_wrapped` 绘制。
    pub fn measure_wrapped(
        &mut self,
        text: &str,
        size: f32,
        max_width: f64,
        weight: FontWeight,
    ) -> TextMetrics {
        let buffer = self.layout_text(text, size, weight, Some(max_width as f32));
        metrics_from_buffer(&buffer, size)
    }

    /// 将 `text` 绘制进 vello `Scene`，`(x, y)` 为文字**外接框左上角**（y 向下为正）。
    ///
    /// 注意：`(x, y)` 不是基线原点——基线在 `y + run.line_y`（cosmic_text 布局给出的
    /// 首行基线偏移，约等于 `y + ascent`），文字整体从 y 这条顶边往下排。
    ///
    /// # 参数
    /// - `scene`  — 目标 vello Scene（可变引用，本帧结束前不会提交）
    /// - `text`   — UTF-8 文本（Latin 走 DejaVu Sans，CJK 走 Noto Sans SC）
    /// - `x`, `y` — 文字外接框左上角坐标（Scene 像素坐标，y 向下为正）
    /// - `size`   — 字体大小（像素，如 16.0 / 24.0 / 48.0）
    /// - `color`  — 文字颜色（`vello::peniko::Color`，常用色见文末调色板常量）
    pub fn draw_text(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        x: f64,
        y: f64,
        size: f32,
        color: Color,
    ) {
        self.draw_text_w(scene, text, x, y, size, color, FontWeight::Regular);
    }

    /// 带字重版 `draw_text`（坐标语义同 `draw_text`）。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_w(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        x: f64,
        y: f64,
        size: f32,
        color: Color,
        weight: FontWeight,
    ) {
        // cosmic-text Layout（与 measure 共用同一条 shaping 路径）后逐行送 vello
        let buffer = self.layout_text(text, size, weight, None);
        self.draw_buffer(scene, &buffer, x, y, color);
    }

    /// 限宽绘制：`text` 在 `max_width` 像素内自动换行，多行绘制进 Scene。
    ///
    /// 坐标语义同 `draw_text`：`(x, y)` 为整段文字**外接框左上角**（y 向下为正）。
    /// shaping 路径与 `measure_wrapped` 完全一致（同 `layout_text` + Some(max_width)），
    /// 测得的高度与画出的严格相同；返回值即 `measure_wrapped` 同口径的 `TextMetrics`，
    /// 调用方可直接用 `line_height` 累计下一段文本的 y 起点（气泡流式排版）。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_wrapped(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        x: f64,
        y: f64,
        max_width: f64,
        size: f32,
        color: Color,
        weight: FontWeight,
    ) -> TextMetrics {
        let buffer = self.layout_text(text, size, weight, Some(max_width as f32));
        // 先汇总测量再绘制：两步都只读 buffer，buffer 是 owned 值与 self 无借用冲突
        let m = metrics_from_buffer(&buffer, size);
        self.draw_buffer(scene, &buffer, x, y, color);
        m
    }

    /// 内部辅助：把已完成 layout 的 Buffer 逐 `LayoutRun` 绘制进 vello Scene。
    ///
    /// `draw_text_w`（单行）与 `draw_text_wrapped`（多行）共用本路径——循环本就按
    /// `run.line_y` 逐行定基线，天然支持多行。`(x, y)` 为整段文字外接框左上角。
    fn draw_buffer(
        &mut self,
        scene: &mut vello::Scene,
        buffer: &Buffer,
        x: f64,
        y: f64,
        color: Color,
    ) {
        // 逐 LayoutRun 收集 glyph，按 font_id 分组后送 vello
        for run in buffer.layout_runs() {
            let baseline_y = y + run.line_y as f64;

            let mut current_font_id: Option<fontdb::ID> = None;
            let mut current_weight: Option<fontdb::Weight> = None;
            let mut glyph_batch: Vec<Glyph> = Vec::new();
            let mut batch_font_data: Option<(FontData, f32)> = None;

            for glyph in run.glyphs.iter() {
                let glyph_font_id = glyph.font_id;
                let glyph_weight = glyph.font_weight;
                let glyph_size = glyph.font_size;

                let same_font = current_font_id == Some(glyph_font_id)
                    && current_weight == Some(glyph_weight);

                if !same_font {
                    // Flush 上一批
                    if !glyph_batch.is_empty() {
                        if let Some((fd, fs)) = batch_font_data.take() {
                            flush_glyph_batch(scene, &fd, fs, x, baseline_y, color, &glyph_batch);
                        }
                        glyph_batch.clear();
                    }

                    // 准备新字体的 FontData
                    if let Some(font) =
                        self.font_system.get_font(glyph_font_id, glyph_weight)
                    {
                        let bytes: Vec<u8> = font.data().to_vec();
                        let blob = Blob::new(Arc::new(bytes) as Arc<dyn AsRef<[u8]> + Send + Sync>);
                        let face_index = 0u32;
                        let font_data = FontData::new(blob, face_index);

                        batch_font_data = Some((font_data, glyph_size));
                        current_font_id = Some(glyph_font_id);
                        current_weight = Some(glyph_weight);
                    } else {
                        eprintln!(
                            "[TextRenderer] get_font 返回 None for font_id={:?} weight={:?}，glyph 跳过",
                            glyph_font_id, glyph_weight
                        );
                        current_font_id = None;
                        current_weight = None;
                        continue;
                    }
                }

                let gx = (x as f32) + glyph.x + glyph.x_offset * glyph_size;
                let gy = baseline_y as f32;

                glyph_batch.push(Glyph {
                    id: glyph.glyph_id as u32,
                    x: gx,
                    y: gy,
                });
            }

            // Flush 最后一批
            if !glyph_batch.is_empty() {
                if let Some((fd, fs)) = batch_font_data {
                    flush_glyph_batch(scene, &fd, fs, x, baseline_y, color, &glyph_batch);
                }
            }
        }
    }

    /// 以 `center_x` 为水平中心、`top_y` 为外接框顶部，居中绘制文字并返回测量结果。
    ///
    /// 内部先 `measure` 再 `draw_text`，即同一段文本 shaping 两次；首配 UI 每帧
    /// 整体重建 Scene 本就逐帧重排，这点开销可接受，不做缓存。
    pub fn draw_text_centered(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        center_x: f64,
        top_y: f64,
        size: f32,
        color: Color,
    ) -> TextMetrics {
        self.draw_text_centered_w(scene, text, center_x, top_y, size, color, FontWeight::Regular)
    }

    /// 带字重版 `draw_text_centered`。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_centered_w(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        center_x: f64,
        top_y: f64,
        size: f32,
        color: Color,
        weight: FontWeight,
    ) -> TextMetrics {
        let m = self.measure_w(text, size, weight);
        self.draw_text_w(scene, text, center_x - m.width / 2.0, top_y, size, color, weight);
        m
    }

    /// 在矩形盒 `(x0, y0)-(x1, y1)` 内绘制文字并返回测量结果。
    ///
    /// 垂直方向：盒内居中，top_y = y0 + ((y1-y0) − 总行高) / 2。
    /// 水平方向：按 `halign` 对齐——`Left(pad)` 左对齐带左内边距，`Center` 水平居中。
    ///
    /// 内部先 `measure` 再 `draw_text`（两次 shaping），开销说明见 `draw_text_centered`。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_in_box(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        size: f32,
        color: Color,
        halign: HAlign,
    ) -> TextMetrics {
        self.draw_text_in_box_w(scene, text, x0, y0, x1, y1, size, color, halign, FontWeight::Regular)
    }

    /// 带字重版 `draw_text_in_box`（选中 badge / 主按钮文字用 Semibold）。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_in_box_w(
        &mut self,
        scene: &mut vello::Scene,
        text: &str,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        size: f32,
        color: Color,
        halign: HAlign,
        weight: FontWeight,
    ) -> TextMetrics {
        let m = self.measure_w(text, size, weight);
        let top_y = y0 + ((y1 - y0) - m.line_height) / 2.0;
        let x = match halign {
            HAlign::Left(pad) => x0 + pad,
            HAlign::Center => (x0 + x1) / 2.0 - m.width / 2.0,
            HAlign::Right(pad) => x1 - pad - m.width,
        };
        self.draw_text_w(scene, text, x, top_y, size, color, weight);
        m
    }
}

/// 内部辅助：从已完成 layout 的 Buffer 汇总测量结果（measure_w / measure_wrapped /
/// draw_text_wrapped 共用，保证单行与限宽多行同一汇总口径）。
///
/// 口径（cosmic-text 0.19 `LayoutRun` 字段）：
/// - `width`       = 所有行 `line_w` 的最大值
/// - `ascent`      = 首行 `line_y - line_top`（基线偏移 − 行顶偏移）
/// - `line_height` = 各行 `line_height` 之和（单行即 size*1.2）
///
/// 空文本不产出 LayoutRun 时返回 width=0、ascent=0、line_height=size*1.2（名义单行高）。
fn metrics_from_buffer(buffer: &Buffer, size: f32) -> TextMetrics {
    let mut width: f64 = 0.0;
    let mut total_height: f64 = 0.0;
    let mut ascent: f64 = 0.0;
    let mut first = true;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w as f64);
        total_height += run.line_height as f64;
        if first {
            // 首行 ascent = 基线偏移(line_y) − 行顶偏移(line_top)
            ascent = (run.line_y - run.line_top) as f64;
            first = false;
        }
    }
    if first {
        // 空文本等场景可能不产出任何 run：宽 0，高按名义单行行高兜底
        total_height = (size * 1.2) as f64;
    }

    TextMetrics {
        width,
        ascent,
        line_height: total_height,
    }
}

/// 内部辅助：把一批同字体的 glyph 送进 vello Scene。
fn flush_glyph_batch(
    scene: &mut vello::Scene,
    font_data: &FontData,
    font_size: f32,
    _origin_x: f64,
    _baseline_y: f64,
    color: Color,
    glyphs: &[Glyph],
) {
    scene
        .draw_glyphs(font_data)
        .font_size(font_size)
        .transform(Affine::IDENTITY)
        .brush(color)
        .draw(Fill::NonZero, glyphs.iter().copied());
}

// ─────────────────────────────────────────────────────────────────────────────
// 便利无状态函数（适合一次性渲染·不缓存 FontSystem）
// ─────────────────────────────────────────────────────────────────────────────

/// 无状态文字绘制便利函数（每次调用重建 FontSystem，仅适合调试或极低频场景）。
pub fn draw_text(
    scene: &mut vello::Scene,
    text: &str,
    x: f64,
    y: f64,
    size: f32,
    color: Color,
) {
    let mut renderer = TextRenderer::new();
    renderer.draw_text(scene, text, x, y, size, color);
}

// ─────────────────────────────────────────────────────────────────────────────
// 文字调色板常量（Mac 风格定稿）
// ─────────────────────────────────────────────────────────────────────────────

/// 主文字色（Mac 近黑 rgba8 29,29,31）— 浅底上的标题与正文
pub const TEXT_PRIMARY: Color = Color::from_rgba8(29, 29, 31, 255);
/// 白色文字（rgba8 255,255,255）— 系统蓝按钮上的文字
pub const TEXT_WHITE: Color = Color::from_rgba8(255, 255, 255, 255);
/// 弱文字（Mac 灰 rgba8 134,134,139）— 辅助说明
pub const TEXT_MUTED: Color = Color::from_rgba8(134, 134, 139, 255);

// ─────────────────────────────────────────────────────────────────────────────
// 测试
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 TextRenderer 构造不 panic + 两个嵌入字体均已注册（fontdb len >= 2）
    #[test]
    fn text_renderer_constructs_with_embedded_fonts() {
        let r = TextRenderer::new();
        // DejaVu + NotoSansSC 各至少贡献 1 个 face，总计 >= 2
        assert!(
            r.font_system.db().len() >= 2,
            "expected >=2 embedded fonts, got {}",
            r.font_system.db().len()
        );
    }

    /// 验证文字调色板常量值正确（Mac 风格定稿）
    #[test]
    fn text_palette_constants_are_correct() {
        let p = TEXT_PRIMARY.to_rgba8();
        assert_eq!(p.r, 29);
        assert_eq!(p.g, 29);
        assert_eq!(p.b, 31);
        assert_eq!(p.a, 255);

        let m = TEXT_MUTED.to_rgba8();
        assert_eq!(m.r, 134);
        assert_eq!(m.g, 134);
        assert_eq!(m.b, 139);
        assert_eq!(m.a, 255);

        let w = TEXT_WHITE.to_rgba8();
        assert_eq!(w.r, 255);
        assert_eq!(w.g, 255);
        assert_eq!(w.b, 255);
        assert_eq!(w.a, 255);
    }

    /// measure：非空 ASCII 文本宽度 > 0，单行高 ≈ size*1.2（纯逻辑，不依赖 GPU）
    #[test]
    fn measure_ascii_text_has_positive_width_and_nominal_line_height() {
        let mut r = TextRenderer::new();
        let m = r.measure("Hello AgentX", 16.0);
        assert!(m.width > 0.0, "ASCII 文本宽度应 > 0，实际 {}", m.width);
        assert!(
            (m.line_height - 19.2).abs() < 0.05,
            "单行高应 ≈ 16*1.2=19.2，实际 {}",
            m.line_height
        );
        assert!(m.ascent > 0.0, "首行 ascent 应 > 0，实际 {}", m.ascent);
    }

    /// measure：中文文本（NotoSansSC fallback 路径）宽度 > 0（纯逻辑，不依赖 GPU）
    #[test]
    fn measure_cjk_text_has_positive_width() {
        let mut r = TextRenderer::new();
        let m = r.measure("欢迎使用", 16.0);
        assert!(m.width > 0.0, "中文文本宽度应 > 0，实际 {}", m.width);
    }

    /// measure：空字符串宽度 == 0 且不 panic（纯逻辑，不依赖 GPU）
    #[test]
    fn measure_empty_string_is_zero_width_no_panic() {
        let mut r = TextRenderer::new();
        let m = r.measure("", 16.0);
        assert_eq!(m.width, 0.0, "空字符串宽度应为 0");
    }

    /// measure_wrapped：长 ASCII 文本限宽 200 应换行——总高 > 1.5 倍单行高、宽 ≤ 200.5；
    /// 同文本不限宽 measure_w 仍为单行（纯逻辑，不依赖 GPU）
    #[test]
    fn measure_wrapped_long_ascii_wraps_within_max_width() {
        let mut r = TextRenderer::new();
        let size = 16.0_f32;
        // 重复单词 30 次（"wrap wrap … wrap"），不限宽时远超 200px
        let long_text = vec!["wrap"; 30].join(" ");

        let wrapped = r.measure_wrapped(&long_text, size, 200.0, FontWeight::Regular);
        assert!(
            wrapped.line_height > (size * 1.2 * 1.5) as f64,
            "限宽 200 下总行高应 > 单行高×1.5（确实换了行），实际 {}",
            wrapped.line_height
        );
        assert!(
            wrapped.width <= 200.5,
            "限宽 200 下宽度应 ≤ 200.5，实际 {}",
            wrapped.width
        );

        // 对照：同文本不限宽 measure_w 单行，行高 == size*1.2
        let single = r.measure_w(&long_text, size, FontWeight::Regular);
        assert!(
            (single.line_height - (size * 1.2) as f64).abs() < 0.05,
            "不限宽应为单行，行高应 ≈ 19.2，实际 {}",
            single.line_height
        );
        assert!(
            single.width > 200.0,
            "不限宽单行宽度应远超 200（换行对照前提），实际 {}",
            single.width
        );
    }

    /// measure_wrapped：中文长文本限宽 180 也应多行（NotoSansSC + CJK 逐字断行路径）
    #[test]
    fn measure_wrapped_long_cjk_wraps_within_max_width() {
        let mut r = TextRenderer::new();
        let size = 16.0_f32;
        // 17 字 × 2 遍 = 34 字 × 16px ≈ 544px ≫ 180px，必然换行
        let long_cjk = "欢迎使用智能体操作系统首次配置向导".repeat(2);

        let wrapped = r.measure_wrapped(&long_cjk, size, 180.0, FontWeight::Regular);
        assert!(
            wrapped.line_height > (size * 1.2 * 1.5) as f64,
            "中文限宽 180 下总行高应 > 单行高×1.5（多行），实际 {}",
            wrapped.line_height
        );
        assert!(
            wrapped.width <= 180.5,
            "中文限宽 180 下宽度应 ≤ 180.5，实际 {}",
            wrapped.width
        );
    }
}
