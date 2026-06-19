//! dashboard-demo — AgentX OS 系统健康一屏渲染 smoke test (Linux-only)
//!
//! T8 看图审：构造代表性 DashboardState 各出一张 PNG（headless·宇 Linux 渲）。
//!   1. 健康态（资源充裕·daemon 在线·有最近动作）
//!   2. 高负载 + 未知混合态（CPU/磁盘高位变橙/红·身份未激活·部分字段未知）
//!   3. 空态（全未知 + 无最近动作·验证占位「未知」「暂无记录」不空屏）
//!   4. 返回按钮 hover（验证 hover 渲染）
//!
//! Run:
//!   cargo run --example dashboard-demo -p agentx-interaction

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("dashboard-demo is Linux-only");
}

#[cfg(target_os = "linux")]
const WIDTH: u32 = 960;
#[cfg(target_os = "linux")]
const HEIGHT: u32 = 720;

#[cfg(target_os = "linux")]
fn main() {
    use agentx_interaction::gui::dashboard::{
        AgentStatus, DashboardState, RecentAction, SystemVitals,
    };
    use agentx_interaction::gui::render::VelloRenderer;
    use agentx_interaction::gui::text::TextRenderer;

    const GB: u64 = 1024 * 1024 * 1024;

    eprintln!("[dashboard-demo] 系统健康一屏 UI 渲染 smoke test（4 状态）");

    let mut text_renderer = TextRenderer::new();
    let mut renderer =
        VelloRenderer::new(WIDTH, HEIGHT).expect("[dashboard-demo] VelloRenderer::new failed");
    eprintln!("[dashboard-demo] renderer OK ({WIDTH}x{HEIGHT})");

    let mut outputs: Vec<String> = Vec::new();

    let sample_actions = || {
        vec![
            RecentAction {
                kind: "self_check_passed".into(),
                description: "自检通过：所有能力探针正常".into(),
                time_label: "06-14 14:32".into(),
            },
            RecentAction {
                kind: "runtime_status".into(),
                description: "运行时心跳：CPU/内存正常，无异常".into(),
                time_label: "06-14 14:30".into(),
            },
            RecentAction {
                kind: "registration_completed".into(),
                description: "身份激活完成，已向 Root 注册".into(),
                time_label: "06-14 14:28".into(),
            },
        ]
    };

    // ── 状态 1：健康态 ──────────────────────────────────────────────────────
    let healthy = DashboardState {
        vitals: SystemVitals {
            cpu_percent: Some(23.0),
            mem_used_bytes: Some(3 * GB + GB / 2),
            mem_total_bytes: Some(16 * GB),
            disk_used_bytes: Some(48 * GB),
            disk_total_bytes: Some(256 * GB),
            uptime_secs: Some(86_400 * 3 + 3_600 * 5 + 60 * 12),
        },
        agent: AgentStatus {
            daemon_running: true,
            identity: Some("agin:agentx:7f3a9c21".into()),
            last_reasoning: Some("正在监控系统资源，一切正常。".into()),
        },
        recent_actions: sample_actions(),
        locale: Default::default(),
        focus: None,
    };
    outputs.push(render_one("1-healthy", &healthy, &mut renderer, &mut text_renderer, None));

    // ── 状态 2：高负载 + 部分未知 ─────────────────────────────────────────────
    let busy = DashboardState {
        vitals: SystemVitals {
            cpu_percent: Some(92.0), // 红
            mem_used_bytes: Some(12 * GB),
            mem_total_bytes: Some(16 * GB), // 75% → 橙
            disk_used_bytes: None,          // 未知
            disk_total_bytes: None,
            uptime_secs: Some(60 * 47),
        },
        agent: AgentStatus {
            daemon_running: false,
            identity: None, // 未激活 → 未知
            last_reasoning: None,
        },
        recent_actions: vec![RecentAction {
            kind: "self_check_failed".into(),
            description: "自检失败：磁盘探针无响应".into(),
            time_label: "06-14 14:35".into(),
        }],
        locale: Default::default(),
        focus: None,
    };
    outputs.push(render_one("2-busy", &busy, &mut renderer, &mut text_renderer, None));

    // ── 状态 3：全未知空态 ────────────────────────────────────────────────────
    let empty = DashboardState::unknown();
    outputs.push(render_one("3-empty", &empty, &mut renderer, &mut text_renderer, None));

    // ── 状态 4：返回按钮 hover ────────────────────────────────────────────────
    outputs.push(render_one(
        "4-hover",
        &healthy,
        &mut renderer,
        &mut text_renderer,
        Some(&agentx_interaction::gui::dashboard_ui::DashboardHitElement::BackButton),
    ));

    eprintln!("[dashboard-demo] DONE — 4 张 PNG：");
    for path in &outputs {
        eprintln!("[dashboard-demo]   {path}");
    }
}

/// 渲染单个 DashboardState 到 `/tmp/agentx-dash-<label>.png`，返回路径。
#[cfg(target_os = "linux")]
fn render_one(
    label: &str,
    state: &agentx_interaction::gui::dashboard::DashboardState,
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    text_renderer: &mut agentx_interaction::gui::text::TextRenderer,
    hovered: Option<&agentx_interaction::gui::dashboard_ui::DashboardHitElement>,
) -> String {
    use agentx_interaction::gui::dashboard_ui::build_dashboard_scene;

    let scene = build_dashboard_scene(state, WIDTH, HEIGHT, text_renderer, hovered);
    let pixels = renderer
        .render_external_scene_to_png(&scene)
        .unwrap_or_else(|e| panic!("[dashboard-demo] {label}: render failed: {e}"));

    // 像素验证：取内容区中段左缘（画布浅灰 rgb(242,242,247)）。
    let bg_idx = ((HEIGHT as usize * 3 / 4) * WIDTH as usize + 6) * 4;
    let bg = (pixels[bg_idx], pixels[bg_idx + 1], pixels[bg_idx + 2]);
    eprintln!("[dashboard-demo] {label}: bg RGBA=({},{},{},{})", bg.0, bg.1, bg.2, pixels[bg_idx + 3]);
    assert_ne!(bg, (0u8, 0u8, 0u8), "[dashboard-demo] {label}: 全黑 — 渲染失败");
    let approx = |a: u8, e: u8| (a as i16 - e as i16).abs() <= 6;
    assert!(
        approx(bg.0, 242) && approx(bg.1, 242) && approx(bg.2, 247),
        "[dashboard-demo] {label}: 背景像素 {bg:?} 偏离浅灰画布 rgb(242,242,247)"
    );

    let output_path = format!("/tmp/agentx-dash-{label}.png");
    let file = std::fs::File::create(&output_path)
        .unwrap_or_else(|e| panic!("[dashboard-demo] {label}: cannot create PNG: {e}"));
    let mut enc = png::Encoder::new(file, WIDTH, HEIGHT);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .unwrap_or_else(|e| panic!("[dashboard-demo] {label}: PNG header failed: {e}"));
    writer
        .write_image_data(&pixels)
        .unwrap_or_else(|e| panic!("[dashboard-demo] {label}: PNG write failed: {e}"));
    eprintln!("[dashboard-demo] {label}: PNG saved -> {output_path}");
    output_path
}
