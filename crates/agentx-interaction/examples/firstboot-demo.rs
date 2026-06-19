//! firstboot-demo — AgentX OS 首配表单渲染 + 文字集成 smoke test (Linux-only)
//!
//! T-graphical-1 任务：接口拼接验收（G4 扩展为 5 个代表性状态各出一张 PNG）
//!   1. 构造 5 个代表性 FirstbootState（DHCP / 静态IP带焦点 / 远端LLM / 身份激活 / Done）
//!   2. build_firstboot_scene → vello::Scene（真中文文字由场景内部渲染）
//!   3. VelloRenderer::render_external_scene_to_png → RGBA readback（渲染器构造一次复用）
//!   4. 每张图断言背景像素 ≈ Mac 风格浅灰画布 rgb(242,242,247) 并写出 PNG
//!   5. DRM 真上屏：默认关闭，设 AGENTX_DEMO_DRM=1 才执行（用第 1 张场景，避免每次渲图都占屏 120s）
//!
//! Run:
//!   cargo run --example firstboot-demo -p agentx-interaction
//!   AGENTX_DEMO_DRM=1 cargo run --example firstboot-demo -p agentx-interaction   # 带真上屏

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("firstboot-demo is Linux-only");
}

/// headless 渲图分辨率（5 张 PNG 统一 800x600）
#[cfg(target_os = "linux")]
const WIDTH: u32 = 800;
#[cfg(target_os = "linux")]
const HEIGHT: u32 = 600;

#[cfg(target_os = "linux")]
fn main() {
    use agentx_interaction::gui::{
        firstboot::{
            FieldId, FirstbootState, FirstbootStep, IdentityConfig, LlmConfig, NetworkConfig,
        },
        render::VelloRenderer,
        text::TextRenderer,
    };

    eprintln!("[firstboot-demo] T-graphical-1 首配 UI + 文字渲染 smoke test（5 状态）");

    // ── 渲染器构造一次，5 张图循环复用（不重建 FontSystem / wgpu device）────
    let mut text_renderer = TextRenderer::new();
    eprintln!("[firstboot-demo] TextRenderer::new OK");
    let mut renderer = VelloRenderer::new(WIDTH, HEIGHT)
        .expect("[firstboot-demo] VelloRenderer::new failed");
    eprintln!("[firstboot-demo] VelloRenderer::new OK ({}x{})", WIDTH, HEIGHT);

    // ── 5 个代表性状态（覆盖信息条 / 焦点高亮+输入回显 / 三输入框 / 按钮全显 / 完成页）──
    let cases: [(&str, FirstbootState); 5] = [
        // 1. 网络步 + DHCP：无输入字段，呈现「自动获取」信息条形态
        (
            "1-network-dhcp",
            FirstbootState {
                current_step: FirstbootStep::NetworkSetup,
                network: NetworkConfig::Dhcp,
                ..Default::default()
            },
        ),
        // 2. 网络步 + 静态 IP：焦点落在 IP 字段，验证焦点高亮 + 输入回显
        (
            "2-network-static",
            FirstbootState {
                current_step: FirstbootStep::NetworkSetup,
                network: NetworkConfig::Static {
                    ip: "192.0.2.10".into(),
                    prefix_len: 24,
                    gateway: "192.168.1.1".into(),
                    dns: vec!["223.5.5.5".into()],
                },
                focused_field: Some(FieldId::StaticIp),
                ..Default::default()
            },
        ),
        // 3. LLM 步 + 远端 API：三个输入框带回显
        (
            "3-llm-remote",
            FirstbootState {
                current_step: FirstbootStep::LlmSetup,
                llm: LlmConfig::RemoteApi {
                    base_url: "https://api.deepseek.com".into(),
                    api_key: "sk-demo-key".into(),
                    model_id: "deepseek-chat".into(),
                },
                ..Default::default()
            },
        ),
        // 4. 身份激活步 + 在线注册：完成/跳过/上一步按钮全显
        (
            "4-identity",
            FirstbootState {
                current_step: FirstbootStep::IdentityActivation,
                identity: IdentityConfig::RegisterOnline {
                    agin_endpoint: "https://www.aiagentnet.cloud".into(),
                    operator_credential: "demo-credential".into(),
                    organization_id: "org-demo-0001".into(),
                    office_license_token: String::new(),
                },
                machine_anchor: "3a7bd3e2360a3d29eea436fcfb7e44c735d117c42d1c1835420b6b9942dd4f1b".into(),
                ..Default::default()
            },
        ),
        // 5. 完成页
        (
            "5-done",
            FirstbootState {
                current_step: FirstbootStep::Done,
                ..Default::default()
            },
        ),
    ];

    // ── 循环渲染 5 张 PNG（每张做背景像素断言）────────────────────────────
    let mut outputs: Vec<String> = Vec::with_capacity(cases.len() + 1);
    for (label, state) in &cases {
        outputs.push(render_state(label, state, &mut renderer, &mut text_renderer));
    }

    // ── 第 6 张：hover 态变体（DHCP 步「下一步」按钮悬停·验证 hover 渲染链）──
    {
        use agentx_interaction::gui::firstboot_ui::{
            build_firstboot_scene_with_layout, firstboot_layout, HitElement,
        };
        let state = &cases[0].1;
        let layout = firstboot_layout(state, WIDTH, HEIGHT);
        let scene = build_firstboot_scene_with_layout(
            state, &layout, WIDTH, HEIGHT, &mut text_renderer,
            Some(&HitElement::NextButton),
        );
        let pixels = renderer
            .render_external_scene_to_png(&scene)
            .expect("[firstboot-demo] 6-hover: render failed");
        let output_path = "/tmp/agentx-fb-6-hover.png".to_string();
        write_png(&output_path, &pixels);
        eprintln!("[firstboot-demo] 6-hover: PNG saved -> {output_path}");
        outputs.push(output_path);
    }

    // ── DRM 真上屏（默认纯 headless；AGENTX_DEMO_DRM=1 才执行·用第 1 张场景）──
    if std::env::var("AGENTX_DEMO_DRM").as_deref() == Ok("1") {
        eprintln!("[firstboot-demo] AGENTX_DEMO_DRM=1 — attempting DRM scanout...");
        match do_drm_present(&cases[0].1, &mut text_renderer) {
            Ok(()) => eprintln!("[firstboot-demo] DRM present OK — 上屏 120s 完成"),
            Err(e) => eprintln!("[firstboot-demo] DRM present SKIPPED: {}", e),
        }
    } else {
        eprintln!("[firstboot-demo] DRM 上屏跳过（设 AGENTX_DEMO_DRM=1 启用）");
    }

    // ── 收口：列出全部输出路径 ────────────────────────────────────────────
    eprintln!("[firstboot-demo] DONE — 5 张 PNG：");
    for path in &outputs {
        eprintln!("[firstboot-demo]   {}", path);
    }
}

/// 渲染单个 FirstbootState 到 `/tmp/agentx-fb-<label>.png`，返回输出路径。
///
/// 渲染器复用调用方传入的实例（不每张重建）；每张图做两道像素断言：
///   1. 非黑断言 — 整帧全黑 = 渲染失败
///   2. 背景画布 ≈ Mac 风格浅灰 rgb(242,242,247)（容差 ±6 吸收 sRGB 取整差）
/// PNG 写出辅助（render_state 与 hover 变体共用）
#[cfg(target_os = "linux")]
fn write_png(output_path: &str, pixels: &[u8]) {
    let file = std::fs::File::create(output_path)
        .unwrap_or_else(|e| panic!("[firstboot-demo] cannot create {output_path}: {e}"));
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .unwrap_or_else(|e| panic!("[firstboot-demo] PNG header failed: {e}"));
    writer
        .write_image_data(pixels)
        .unwrap_or_else(|e| panic!("[firstboot-demo] PNG write failed: {e}"));
}

#[cfg(target_os = "linux")]
fn render_state(
    label: &str,
    state: &agentx_interaction::gui::firstboot::FirstbootState,
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    text_renderer: &mut agentx_interaction::gui::text::TextRenderer,
) -> String {
    use agentx_interaction::gui::firstboot_ui::build_firstboot_scene;

    // 1. 构建场景（标题/步骤标签/表单文字均由 build_firstboot_scene 内部渲染）
    let scene = build_firstboot_scene(state, WIDTH, HEIGHT, text_renderer);

    // 2. RGBA readback
    let pixels = renderer
        .render_external_scene_to_png(&scene)
        .unwrap_or_else(|e| panic!("[firstboot-demo] {label}: render failed: {e}"));

    // 3. 像素验证（取 (10,10) 画布边缘点·卡片居中不会盖到这里）
    let bg_idx = (10 * WIDTH as usize + 10) * 4;
    let bg = (pixels[bg_idx], pixels[bg_idx + 1], pixels[bg_idx + 2]);
    eprintln!(
        "[firstboot-demo] {label}: pixel bg(10,10) RGBA=({},{},{},{})",
        bg.0, bg.1, bg.2, pixels[bg_idx + 3]
    );
    // 非黑断言：整帧全黑 = 渲染管线失败
    assert_ne!(bg, (0u8, 0u8, 0u8), "[firstboot-demo] {label}: frame is pure black — render failed");
    // 背景画布断言：Mac 风格浅灰 rgb(242,242,247)
    let approx = |actual: u8, expect: u8| (actual as i16 - expect as i16).abs() <= 6;
    assert!(
        approx(bg.0, 242) && approx(bg.1, 242) && approx(bg.2, 247),
        "[firstboot-demo] {label}: 背景像素 {:?} 偏离浅灰画布 rgb(242,242,247)",
        bg
    );

    // 4. 写出 PNG
    let output_path = format!("/tmp/agentx-fb-{label}.png");
    let file = std::fs::File::create(&output_path)
        .unwrap_or_else(|e| panic!("[firstboot-demo] {label}: cannot create PNG file: {e}"));
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .unwrap_or_else(|e| panic!("[firstboot-demo] {label}: PNG header failed: {e}"));
    writer
        .write_image_data(&pixels)
        .unwrap_or_else(|e| panic!("[firstboot-demo] {label}: PNG write failed: {e}"));
    eprintln!("[firstboot-demo] {label}: PNG saved -> {}", output_path);

    output_path
}

#[cfg(target_os = "linux")]
fn do_drm_present(
    state: &agentx_interaction::gui::firstboot::FirstbootState,
    text_renderer: &mut agentx_interaction::gui::text::TextRenderer,
) -> Result<(), String> {
    use agentx_interaction::gui::{
        drm_backend::DrmBackend,
        firstboot_ui::build_firstboot_scene,
        render::VelloRenderer,
        session::GuiSession,
    };

    // DRM open（经共享 GuiSession·session 先声明→drm 后声明→drm 先 drop 销 fb·session 后 drop 归还 master）
    let mut session = GuiSession::open().map_err(|e| format!("GuiSession::open: {e}"))?;
    let mut drm = DrmBackend::open(&mut session).map_err(|e| format!("DrmBackend::open: {e}"))?;
    let (w, h) = drm.dimensions();
    eprintln!("[firstboot-demo] DRM dimensions: {}x{}", w, h);

    // 用屏幕分辨率渲染 firstboot 场景。
    // 标题与步骤标签已由 build_firstboot_scene 内部渲染（真实 UI）——
    // 不再叠加额外英文标题（旧版叠绘造成顶部残影与中英标签重复）。
    let scene = build_firstboot_scene(state, w, h, text_renderer);

    // 渲染到 RGBA
    let mut renderer = VelloRenderer::new(w, h).map_err(|e| format!("VelloRenderer: {e}"))?;
    let rgba = renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| format!("render_external_scene_rgba: {e}"))?;

    // 上屏
    drm.present(&rgba).map_err(|e| format!("drm.present: {e}"))?;
    eprintln!("[firstboot-demo] DRM page-flip done — 保持 120s (kent 看屏)");
    std::thread::sleep(std::time::Duration::from_secs(120));
    // DrmBackend Drop 自动释放 FB + dumb buffer + DRM master

    Ok(())
}
