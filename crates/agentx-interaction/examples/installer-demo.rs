//! installer-demo — AgentOS X 安装引导 UI 渲染 smoke test (Linux-only)
//!
//! 安装引导 GUI 任务：headless 渲图验收（6 个代表性状态各出一张 PNG）
//!   1. 用 InstallerState 状态机真实流转出 6 个状态（欢迎 / 选盘 / 选盘错误 /
//!      确认 / 进度 63% / 完成）——顺带 smoke 状态机本身
//!   2. build_installer_scene → vello::Scene（页眉/圆点/磁盘卡/进度条由场景内部渲染）
//!   3. VelloRenderer::render_external_scene_to_png → RGBA readback（渲染器构造一次复用）
//!   4. 每张图断言背景像素 ≈ Mac 风格浅灰画布 rgb(242,242,247) 并写出 PNG
//!
//! Run:
//!   cargo run --example installer-demo -p agentx-interaction

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("installer-demo is Linux-only");
}

/// headless 渲图分辨率（6 张 PNG 统一 800x600）
#[cfg(target_os = "linux")]
const WIDTH: u32 = 800;
#[cfg(target_os = "linux")]
const HEIGHT: u32 = 600;

#[cfg(target_os = "linux")]
fn main() {
    use agentx_interaction::gui::{
        installer::{DiskInfo, InstallerEvent, InstallerState, InstallerStep},
        render::VelloRenderer,
        text::TextRenderer,
    };

    eprintln!("[installer-demo] 安装引导 UI 渲染 smoke test（6 状态）");

    // ── 渲染器构造一次，6 张图循环复用（不重建 FontSystem / wgpu device）────
    let mut text_renderer = TextRenderer::new();
    eprintln!("[installer-demo] TextRenderer::new OK");
    let mut renderer = VelloRenderer::new(WIDTH, HEIGHT)
        .expect("[installer-demo] VelloRenderer::new failed");
    eprintln!("[installer-demo] VelloRenderer::new OK ({}x{})", WIDTH, HEIGHT);

    // ── 候选磁盘（真实枚举后续接线·demo 固定三块：NVMe / SATA / 启动 U 盘）──
    let disks = vec![
        DiskInfo {
            name: "NVMe 系统盘".to_string(),
            model: "Samsung 980 PRO".to_string(),
            size_gb: 512,
            is_live_medium: false,
        },
        DiskInfo {
            name: "SATA SSD".to_string(),
            model: "Crucial MX500".to_string(),
            size_gb: 1024,
            is_live_medium: false,
        },
        DiskInfo {
            name: "U盘".to_string(),
            model: "SanDisk Ultra".to_string(),
            size_gb: 32,
            is_live_medium: true,
        },
    ];

    let mut outputs: Vec<String> = Vec::with_capacity(6);
    let mut state = InstallerState::new(disks);

    // ── 场景 1：欢迎页（简体中文选中 = 默认 selected_language=0）───────────
    outputs.push(render_installer("1-welcome", &state, &mut renderer, &mut text_renderer));

    // ── 场景 2：选盘页（三块盘·选中第 0 块 NVMe）────────────────────────────
    state.apply(InstallerEvent::NextStep);
    state.apply(InstallerEvent::SelectDisk(0));
    assert_eq!(state.step, InstallerStep::DiskSelect, "[installer-demo] 应处于选盘步");
    assert_eq!(state.selected_disk, Some(0), "[installer-demo] 第 0 块盘应被选中");
    outputs.push(render_installer("2-disks", &state, &mut renderer, &mut text_renderer));

    // ── 场景 3：尝试选启动介质 → validation_error 红字态（选中仍是第 0 块）──
    state.apply(InstallerEvent::SelectDisk(2));
    assert!(
        state.validation_error.is_some(),
        "[installer-demo] 点选启动介质应置 validation_error"
    );
    assert_eq!(state.selected_disk, Some(0), "[installer-demo] 拒选后选中应保持第 0 块");
    outputs.push(render_installer("3-disks-error", &state, &mut renderer, &mut text_renderer));

    // ── 场景 4：确认页（合法 NextStep 过门·清错误并前进）────────────────────
    state.apply(InstallerEvent::NextStep);
    assert_eq!(state.step, InstallerStep::Confirm, "[installer-demo] 应进入确认步");
    assert!(state.validation_error.is_none(), "[installer-demo] 过门后错误应已清");
    outputs.push(render_installer("4-confirm", &state, &mut renderer, &mut text_renderer));

    // ── 场景 5：进度页（63%·正在复制系统文件）──────────────────────────────
    state.apply(InstallerEvent::NextStep);
    state.apply(InstallerEvent::ProgressTick {
        percent: 63.0,
        stage: "正在复制系统文件…".to_string(),
    });
    assert_eq!(state.step, InstallerStep::Progress, "[installer-demo] 应处于安装进行中");
    outputs.push(render_installer("5-progress", &state, &mut renderer, &mut text_renderer));

    // ── 场景 6：完成页（ProgressTick 到 100 自动转 Complete）────────────────
    state.apply(InstallerEvent::ProgressTick {
        percent: 100.0,
        stage: "安装完成".to_string(),
    });
    assert_eq!(state.step, InstallerStep::Complete, "[installer-demo] 进度 100 应自动完成");
    outputs.push(render_installer("6-complete", &state, &mut renderer, &mut text_renderer));

    // ── 收口：列出全部输出路径 ────────────────────────────────────────────
    eprintln!("[installer-demo] DONE — 6 张 PNG：");
    for path in &outputs {
        eprintln!("[installer-demo]   {}", path);
    }
}

/// 渲染单个 InstallerState 到 `/tmp/agentx-inst-<label>.png`，返回输出路径。
///
/// 渲染器复用调用方传入的实例（不每张重建）；每张图做两道像素断言：
///   1. 非黑断言 — 整帧全黑 = 渲染失败
///   2. 背景画布 ≈ Mac 风格浅灰 rgb(242,242,247)（容差 ±6 吸收 sRGB 取整差）
#[cfg(target_os = "linux")]
fn render_installer(
    label: &str,
    state: &agentx_interaction::gui::installer::InstallerState,
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    text_renderer: &mut agentx_interaction::gui::text::TextRenderer,
) -> String {
    use agentx_interaction::gui::installer_ui::build_installer_scene;

    // 1. 构建安装引导场景（页眉/磁盘卡/进度条文字均由 build_installer_scene 内部渲染）
    let scene = build_installer_scene(state, WIDTH, HEIGHT, text_renderer, None);

    // 2. RGBA readback
    let pixels = renderer
        .render_external_scene_to_png(&scene)
        .unwrap_or_else(|e| panic!("[installer-demo] {label}: render failed: {e}"));

    // 3. 像素验证（取卡片左侧画布点 (10, h/2)·卡片 x 0.14 起不会盖到这里）
    let bg_idx = ((HEIGHT as usize / 2) * WIDTH as usize + 10) * 4;
    let bg = (pixels[bg_idx], pixels[bg_idx + 1], pixels[bg_idx + 2]);
    eprintln!(
        "[installer-demo] {label}: pixel bg(10,{}) RGBA=({},{},{},{})",
        HEIGHT / 2, bg.0, bg.1, bg.2, pixels[bg_idx + 3]
    );
    // 非黑断言：整帧全黑 = 渲染管线失败
    assert_ne!(
        bg,
        (0u8, 0u8, 0u8),
        "[installer-demo] {label}: frame is pure black — render failed"
    );
    // 背景画布断言：Mac 风格浅灰 rgb(242,242,247)
    let approx = |actual: u8, expect: u8| (actual as i16 - expect as i16).abs() <= 6;
    assert!(
        approx(bg.0, 242) && approx(bg.1, 242) && approx(bg.2, 247),
        "[installer-demo] {label}: 背景像素 {:?} 偏离浅灰画布 rgb(242,242,247)",
        bg
    );

    // 4. 写出 PNG
    let output_path = format!("/tmp/agentx-inst-{label}.png");
    let file = std::fs::File::create(&output_path)
        .unwrap_or_else(|e| panic!("[installer-demo] {label}: cannot create PNG file: {e}"));
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .unwrap_or_else(|e| panic!("[installer-demo] {label}: PNG header failed: {e}"));
    writer
        .write_image_data(&pixels)
        .unwrap_or_else(|e| panic!("[installer-demo] {label}: PNG write failed: {e}"));
    eprintln!("[installer-demo] {label}: PNG saved -> {}", output_path);

    output_path
}
