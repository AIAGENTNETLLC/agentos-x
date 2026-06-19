//! compositor-demo — AgentX OS 桌面多窗口合成 smoke test (Linux-only)
//!
//! 验证窗口管理器 MVP：开 3 个内容窗口，按 z 序叠层合成到一帧，各带 macOS 质感装饰
//! （圆角 + 软阴影 + 标题栏 + 红绿灯交通灯 + 标题），焦点窗（栈顶）阴影更明显、
//! 交通灯亮色，失焦窗交通灯灰化。出几张 PNG 看图审：
//!   1. 三窗叠层（焦点 = 最后开/最顶窗·验证 z 序合成 + 装饰 + 失焦灰化）
//!   2. 拖动标题栏后（焦点窗移位·验证 hit→drag→render 闭环）
//!   3. 点另一个窗获焦后（z 序变化·焦点装饰转移）
//!   4. 关闭一个窗后（窗口移除·焦点回落）
//!
//! Run:
//!   cargo run --example compositor-demo -p agentx-interaction

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("compositor-demo is Linux-only");
}

#[cfg(target_os = "linux")]
const WIDTH: u32 = 1280;
#[cfg(target_os = "linux")]
const HEIGHT: u32 = 800;

#[cfg(target_os = "linux")]
fn main() {
    use agentx_interaction::gui::compositor::Compositor;
    use agentx_interaction::gui::render::VelloRenderer;
    use agentx_interaction::gui::text::TextRenderer;
    use agentx_interaction::gui::window::{Rect, WindowKind};

    eprintln!("[compositor-demo] 桌面多窗口合成 smoke test（4 帧）");

    let mut text = TextRenderer::new();
    let mut renderer =
        VelloRenderer::new(WIDTH, HEIGHT).expect("[compositor-demo] VelloRenderer::new failed");
    eprintln!("[compositor-demo] renderer OK ({WIDTH}x{HEIGHT})");

    // 工作区：去掉顶栏 28px 后的可用区。
    let mut comp = Compositor::new(Rect::new(0.0, 28.0, WIDTH as f64, HEIGHT as f64 - 28.0));

    // 开 3 个叠层窗口（后开的在上获焦）。
    let _conv = comp.open(
        WindowKind::Conversation,
        "对话 — AgentX",
        Some(Rect::new(80.0, 80.0, 560.0, 420.0)),
    );
    let _dash = comp.open(
        WindowKind::Dashboard,
        "系统健康",
        Some(Rect::new(360.0, 200.0, 520.0, 400.0)),
    );
    let inst = comp.open(
        WindowKind::Installer,
        "安装器",
        Some(Rect::new(620.0, 120.0, 540.0, 440.0)),
    );

    let mut outputs = Vec::new();

    // 帧 1：三窗叠层（焦点 = inst·最后开）。
    outputs.push(render_frame("1-stacked", &comp, &mut renderer, &mut text));

    // 帧 2：抓焦点窗（inst）标题栏拖动 +60,+40。
    comp.hit(700.0, 135.0); // inst 标题栏空白处
    comp.drag_to(760.0, 175.0);
    comp.end_drag();
    outputs.push(render_frame("2-dragged", &comp, &mut renderer, &mut text));

    // 帧 3：点对话窗内容区获焦（z 序变化·焦点装饰转移到对话窗）。
    comp.hit(150.0, 300.0); // conv 内容区
    outputs.push(render_frame("3-refocus", &comp, &mut renderer, &mut text));

    // 帧 4：关掉安装器窗（点其关闭红灯）。
    // inst 已拖到 (680,160)；红灯圆心 = (680+20, 160+19) = (700,179)。
    if let Some(hit) = comp.hit(700.0, 179.0) {
        comp.apply_hit(hit);
    }
    let _ = inst;
    outputs.push(render_frame("4-closed", &comp, &mut renderer, &mut text));

    eprintln!("[compositor-demo] DONE — {} 张 PNG：", outputs.len());
    for p in &outputs {
        eprintln!("[compositor-demo]   {p}");
    }
}

#[cfg(target_os = "linux")]
fn render_frame(
    label: &str,
    comp: &agentx_interaction::gui::compositor::Compositor,
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    text: &mut agentx_interaction::gui::text::TextRenderer,
) -> String {
    let scene = comp.build_scene(text, WIDTH as f64, HEIGHT as f64);
    let pixels = renderer
        .render_external_scene_to_png(&scene)
        .unwrap_or_else(|e| panic!("[compositor-demo] {label}: render failed: {e}"));

    // 像素验证：桌面背景区（右下角空白·应为浅灰画布 242,242,247·非全黑）。
    let idx = ((HEIGHT as usize - 4) * WIDTH as usize + (WIDTH as usize - 4)) * 4;
    let bg = (pixels[idx], pixels[idx + 1], pixels[idx + 2]);
    assert_ne!(bg, (0u8, 0u8, 0u8), "[compositor-demo] {label}: 全黑 — 渲染失败");
    eprintln!("[compositor-demo] {label}: 桌面背景 RGBA=({},{},{},{})", bg.0, bg.1, bg.2, pixels[idx + 3]);

    let path = format!("/tmp/agentx-compositor-{label}.png");
    let file = std::fs::File::create(&path)
        .unwrap_or_else(|e| panic!("[compositor-demo] {label}: cannot create PNG: {e}"));
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .unwrap_or_else(|e| panic!("[compositor-demo] {label}: PNG header failed: {e}"));
    writer
        .write_image_data(&pixels)
        .unwrap_or_else(|e| panic!("[compositor-demo] {label}: PNG write failed: {e}"));
    eprintln!("[compositor-demo] {label}: PNG saved -> {path}");
    path
}
