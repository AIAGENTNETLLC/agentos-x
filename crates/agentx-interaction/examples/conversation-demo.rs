//! conversation-demo — AgentX OS 对话主入口渲染 smoke test (Linux-only)
//!
//! 双模 v1 任务：对话 UI headless 渲图验收（3 个代表性状态各出一张 PNG）
//!   1. 构造 3 个代表性 ConversationState（欢迎页 / 多消息含长回复换行 / 输入提交后 thinking 态）
//!   2. build_conversation_scene → vello::Scene（顶栏/消息气泡/输入条文字由场景内部渲染）
//!   3. VelloRenderer::render_external_scene_to_png → RGBA readback（渲染器构造一次复用）
//!   4. 每张图断言背景像素 ≈ Mac 风格浅灰画布 rgb(242,242,247) 并写出 PNG
//!
//! Run:
//!   cargo run --example conversation-demo -p agentx-interaction

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("conversation-demo is Linux-only");
}

/// headless 渲图分辨率（3 张 PNG 统一 800x600）
#[cfg(target_os = "linux")]
const WIDTH: u32 = 800;
#[cfg(target_os = "linux")]
const HEIGHT: u32 = 600;

#[cfg(target_os = "linux")]
fn main() {
    use agentx_interaction::gui::{
        conversation::{ChatMessage, ChatRole, ConversationEvent, ConversationState},
        render::VelloRenderer,
        text::TextRenderer,
    };

    eprintln!("[conversation-demo] 对话主入口 UI 渲染 smoke test（3 状态）");

    // ── 渲染器构造一次，3 张图循环复用（不重建 FontSystem / wgpu device）────
    let mut text_renderer = TextRenderer::new();
    eprintln!("[conversation-demo] TextRenderer::new OK");
    let mut renderer = VelloRenderer::new(WIDTH, HEIGHT)
        .expect("[conversation-demo] VelloRenderer::new failed");
    eprintln!("[conversation-demo] VelloRenderer::new OK ({}x{})", WIDTH, HEIGHT);

    let mut outputs: Vec<String> = Vec::with_capacity(3);

    // ── 场景 1：欢迎页（welcome 初始态·1 条 agent 欢迎消息）─────────────────
    let mut state = ConversationState::welcome();
    outputs.push(render_conversation(
        "1-welcome", &state, &mut renderer, &mut text_renderer, None,
    ));

    // ── 场景 2：多消息对话（场景 1 基础上手工 push·含 >120 字长回复，────────
    //    验证 draw_text_wrapped 自动换行·time_label 留空）
    state.messages.push(ChatMessage {
        role: ChatRole::Human,
        text: "帮我看看当前网络配置".to_string(),
        time_label: String::new(),
    });
    state.messages.push(ChatMessage {
        role: ChatRole::Agent,
        text: "当前网络配置如下：本机通过 DHCP 从网关 192.168.1.1 自动获取了地址 \
               192.0.2.10/24，DNS 解析指向 223.5.5.5 与 119.29.29.29，链路为千兆有线\
               以太网，默认路由连通外网正常。防火墙当前放行 SSH(22) 与 HTTPS(443) 两个\
               入站端口，其余端口默认拒绝。过去 24 小时内未观察到地址冲突或丢包异常，\
               整体网络状态健康，可以放心继续身份激活与模型接入步骤。"
            .to_string(),
        time_label: String::new(),
    });
    state.messages.push(ChatMessage {
        role: ChatRole::Human,
        text: "好的，谢谢".to_string(),
        time_label: String::new(),
    });
    state.messages.push(ChatMessage {
        role: ChatRole::Agent,
        text: "不客气，有需要随时叫我。".to_string(),
        time_label: String::new(),
    });
    outputs.push(render_conversation(
        "2-chat", &state, &mut renderer, &mut text_renderer, None,
    ));

    // ── 场景 3：输入提交后的 thinking 态（场景 2 基础上演进）────────────────
    //    input_buffer 置「正在输」→ Submit：入列 human 消息 + agent_thinking=true + 清空缓冲
    state.input_buffer = "正在输".to_string();
    let submitted = state.apply(ConversationEvent::Submit);
    assert!(
        submitted.is_some(),
        "[conversation-demo] Submit 非空输入应返回 Some(提交文本)"
    );
    assert!(
        state.agent_thinking,
        "[conversation-demo] Submit 后 agent_thinking 应为 true"
    );
    assert!(
        state.input_buffer.is_empty(),
        "[conversation-demo] Submit 后输入缓冲应清空"
    );
    outputs.push(render_conversation(
        "3-thinking", &state, &mut renderer, &mut text_renderer, None,
    ));

    // ── 场景 4：输入非空 + 发送按钮 hover（可用态悬停加深·验证 hover 渲染）──
    state.agent_thinking = false;
    state.input_buffer = "看看系统日志".to_string();
    outputs.push(render_conversation(
        "4-hover", &state, &mut renderer, &mut text_renderer,
        Some(&agentx_interaction::gui::conversation_ui::ConvHitElement::SendButton),
    ));

    // ── 收口：列出全部输出路径 ────────────────────────────────────────────
    eprintln!("[conversation-demo] DONE — 4 张 PNG：");
    for path in &outputs {
        eprintln!("[conversation-demo]   {}", path);
    }
}

/// 渲染单个 ConversationState 到 `/tmp/agentx-conv-<label>.png`，返回输出路径。
///
/// 渲染器复用调用方传入的实例（不每张重建）；每张图做两道像素断言：
///   1. 非黑断言 — 整帧全黑 = 渲染失败
///   2. 背景画布 ≈ Mac 风格浅灰 rgb(242,242,247)（容差 ±6 吸收 sRGB 取整差）
#[cfg(target_os = "linux")]
fn render_conversation(
    label: &str,
    state: &agentx_interaction::gui::conversation::ConversationState,
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    text_renderer: &mut agentx_interaction::gui::text::TextRenderer,
    hovered: Option<&agentx_interaction::gui::conversation_ui::ConvHitElement>,
) -> String {
    use agentx_interaction::gui::conversation_ui::build_conversation_scene;

    // 1. 构建对话场景（顶栏/气泡/输入条文字均由 build_conversation_scene 内部渲染）
    let scene = build_conversation_scene(state, WIDTH, HEIGHT, text_renderer, hovered);

    // 2. RGBA readback
    let pixels = renderer
        .render_external_scene_to_png(&scene)
        .unwrap_or_else(|e| panic!("[conversation-demo] {label}: render failed: {e}"));

    // 3. 像素验证（取消息区左缘 (10, h/2)·画布灰；(10,10) 在白色顶栏内会假红）
    let bg_idx = ((HEIGHT as usize / 2) * WIDTH as usize + 10) * 4;
    let bg = (pixels[bg_idx], pixels[bg_idx + 1], pixels[bg_idx + 2]);
    eprintln!(
        "[conversation-demo] {label}: pixel bg(10,{}) RGBA=({},{},{},{})",
        HEIGHT / 2, bg.0, bg.1, bg.2, pixels[bg_idx + 3]
    );
    // 非黑断言：整帧全黑 = 渲染管线失败
    assert_ne!(
        bg,
        (0u8, 0u8, 0u8),
        "[conversation-demo] {label}: frame is pure black — render failed"
    );
    // 背景画布断言：Mac 风格浅灰 rgb(242,242,247)
    let approx = |actual: u8, expect: u8| (actual as i16 - expect as i16).abs() <= 6;
    assert!(
        approx(bg.0, 242) && approx(bg.1, 242) && approx(bg.2, 247),
        "[conversation-demo] {label}: 背景像素 {:?} 偏离浅灰画布 rgb(242,242,247)",
        bg
    );

    // 4. 写出 PNG
    let output_path = format!("/tmp/agentx-conv-{label}.png");
    let file = std::fs::File::create(&output_path)
        .unwrap_or_else(|e| panic!("[conversation-demo] {label}: cannot create PNG file: {e}"));
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .unwrap_or_else(|e| panic!("[conversation-demo] {label}: PNG header failed: {e}"));
    writer
        .write_image_data(&pixels)
        .unwrap_or_else(|e| panic!("[conversation-demo] {label}: PNG write failed: {e}"));
    eprintln!("[conversation-demo] {label}: PNG saved -> {}", output_path);

    output_path
}
