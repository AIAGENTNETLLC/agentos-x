//! drm-pageflip — WP-2B page-flip 事件循环连续刷新验证（Linux-only）
//!
//! Phase: T-graphical WP-2B
//! 目标：用 DrmBackend + VelloRenderer + calloop 0.13 驱动 page-flip 连续刷新动画，
//!       肉眼可见色块横向移动，约 12-15 秒后干净退出（归还 DRM master）。
//!
//! 策略：
//!   1. DrmBackend::open()      — libseat → DRM master → 双缓冲初始化
//!   2. VelloRenderer::new()    — wgpu NVIDIA Vulkan → vello 渲染器
//!   3. 首帧 render + present() — 建立 DRM modeset（set_crtc）
//!   4. calloop EventLoop::try_new() — 创建事件循环
//!   5. 把 DRM card fd 注册为 Generic 读事件源（calloop::generic::Generic）
//!   6. 事件回调：handle_flip_events() → 渲染下一帧 → queue_flip()
//!   7. 主循环 EventLoop::dispatch() × N 帧 → 干净退出
//!
//! 运行（宇 Linux，需 seatd 服务 + DRM master 权限）：
//!   cargo run --example drm-pageflip -p agentx-interaction
//!
//! calloop 0.13 API 说明：
//!   - EventLoop::<Data>::try_new()  创建事件循环
//!   - Generic::new(file, Interest, Mode)  包装 fd 为事件源
//!   - handle.insert_source(source, callback) 注册
//!   - event_loop.dispatch(timeout, &mut data) 单次轮询
//!   - callback 签名：FnMut(Readiness, &mut NoIoDrop<F>, &mut Data) -> Result<PostAction, E>

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("drm-pageflip is Linux-only");
}

#[cfg(target_os = "linux")]
fn main() {
    eprintln!("[drm-pageflip] WP-2B page-flip 事件循环 starting...");
    eprintln!("[drm-pageflip] 目标：NVIDIA RTX3060 / /dev/dri/card0 / DisplayPort 3440x1440");
    eprintln!("[drm-pageflip] 动画：色块横向移动 ~12s，calloop 0.13 驱动");

    if let Err(e) = run() {
        eprintln!("[drm-pageflip] FATAL: {}", e);
        std::process::exit(1);
    }
    eprintln!("[drm-pageflip] Done. DRM master 已归还。");
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use agentx_interaction::gui::drm_backend::DrmBackend;
    use agentx_interaction::gui::render::VelloRenderer;

    use calloop::generic::Generic;
    use calloop::{EventLoop, Interest, Mode, PostAction};
    use std::os::unix::io::{FromRawFd, OwnedFd};
    use std::time::{Duration, Instant};

    // ── Step 1: DRM 后端初始化（双缓冲）────────────────────────────────────────
    eprintln!("[drm-pageflip] 初始化 GuiSession（libseat seat0）...");
    let mut session = agentx_interaction::gui::session::GuiSession::open()?;
    eprintln!("[drm-pageflip] 初始化 DrmBackend（libseat + DRM card）...");
    let mut backend = DrmBackend::open(&mut session)?;
    let (w, h) = backend.dimensions();
    eprintln!("[drm-pageflip] 显示分辨率: {}×{}", w, h);

    // ── Step 2: VelloRenderer 初始化 ────────────────────────────────────────────
    eprintln!("[drm-pageflip] 初始化 VelloRenderer（wgpu Vulkan + vello）...");
    let mut renderer = VelloRenderer::new(w, h)?;
    eprintln!("[drm-pageflip] VelloRenderer 就绪");

    // ── Step 3: 首帧渲染 + set_crtc（建立 DRM modeset）──────────────────────────
    eprintln!("[drm-pageflip] 渲染首帧并建立 DRM modeset...");
    let t = 0.0f32;
    let first_frame = build_animation_frame_rgba(&mut renderer, w, h, t)?;
    backend.present(&first_frame)?;
    eprintln!("[drm-pageflip] >>> set_crtc 成功 — 首帧上物理屏 <<<");

    // ── Step 4: calloop EventLoop 初始化 ────────────────────────────────────────
    // EventLoop::<AppData>::try_new() — Data 类型传共享 app 状态
    eprintln!("[drm-pageflip] 初始化 calloop EventLoop...");

    /// calloop 事件循环共享数据
    struct AppData {
        backend: DrmBackend,
        renderer: VelloRenderer,
        width: u32,
        height: u32,
        frame_count: u32,
        start: Instant,
        /// 动画目标帧数（约 12s × 目标帧率，这里用 flip 完成计数）
        max_frames: u32,
        /// 是否请求退出
        done: bool,
        /// 错误（Option 避免 Box<dyn Error> 在 callback 里难以处理）
        error: Option<String>,
        /// GuiSession 保活（seat 生命周期必须覆盖 backend）。
        /// 必须是最后字段：Rust 按声明顺序 drop，backend 先 drop（用 card fd
        /// 销毁 fb/buffer），_session 最后 drop（close seat 归还 DRM master），
        /// 否则先关 seat 会让 backend drop 时 card fd 失效 = UAF。
        _session: agentx_interaction::gui::session::GuiSession,
    }

    let mut event_loop: EventLoop<AppData> = EventLoop::try_new()?;
    let loop_handle = event_loop.handle();

    // ── Step 5: 把 DRM card fd 注册为 calloop Generic 读事件源 ──────────────────
    //
    // calloop::generic::Generic::new(file, interest, mode) 签名：
    //   pub fn new<F: AsFd>(file: F, interest: Interest, mode: Mode) -> Generic<F, Error>
    //
    // 这里需要 AsFd 的文件类型。DRM card fd 已由 DrmBackend 持有（不能 move out），
    // 我们 dup 出一个 OwnedFd 包装为 calloop Generic，仅用于 epoll 监听可读事件，
    // 实际读事件仍由 backend.handle_flip_events() 在回调里对同一底层 fd 操作。
    //
    // 安全性：dup 出的 fd 与 card 共享同一 DRM 文件描述，receive_events() 读
    // DRM 事件缓冲是幂等的（每次调用消费当前待处理事件），不会重复读。
    let card_fd_raw = backend.card_raw_fd();
    let dup_fd: OwnedFd = unsafe {
        let raw = libc::dup(card_fd_raw);
        if raw < 0 {
            return Err(format!(
                "dup(card_fd) 失败: {}",
                std::io::Error::last_os_error()
            )
            .into());
        }
        OwnedFd::from_raw_fd(raw)
    };

    // calloop Generic::new — 监听读就绪（DRM 事件到达时 fd 变可读）
    // Mode::Level = 水平触发（每次 poll 只要 fd 可读就触发，适合 DRM 事件读取）
    let drm_source = Generic::new(dup_fd, Interest::READ, Mode::Level);

    let mut app_data = AppData {
        _session: session,
        backend,
        renderer,
        width: w,
        height: h,
        frame_count: 0,
        start: Instant::now(),
        max_frames: 200, // 约 12s（实际帧率取决于 vblank，预期 60Hz → ~720 帧；
                         // 这里以小帧数快退出，主要验证机制）
        done: false,
        error: None,
    };

    // 提交第一个 queue_flip，触发事件循环（首帧 present 后立即 flip 一次）
    {
        let t = app_data.start.elapsed().as_secs_f32();
        match build_animation_frame_rgba(&mut app_data.renderer, w, h, t) {
            Ok(rgba) => {
                if let Err(e) = app_data.backend.queue_flip(&rgba) {
                    return Err(format!("首次 queue_flip 失败: {e}").into());
                }
                eprintln!("[drm-pageflip] 首次 queue_flip 提交完成");
            }
            Err(e) => return Err(format!("首帧渲染失败: {e}").into()),
        }
    }

    // 注册 calloop 事件源
    //
    // insert_source 回调签名（Generic<OwnedFd, std::io::Error>）：
    //   FnMut(Readiness, &mut NoIoDrop<OwnedFd>, &mut AppData) -> Result<PostAction, std::io::Error>
    //
    // calloop 在 DRM fd 可读时调用此回调。在回调里：
    //   1. handle_flip_events()  — 读 DRM 事件，交换 front/back，清 flip_pending
    //   2. 渲染下一帧 RGBA
    //   3. queue_flip()          — 提交下一帧 page-flip
    loop_handle.insert_source(drm_source, |_readiness, _fd_meta, data: &mut AppData| {
        // 处理 page-flip 完成事件
        if let Err(e) = data.backend.handle_flip_events() {
            data.error = Some(format!("handle_flip_events 失败: {e}"));
            data.done = true;
            return Ok(PostAction::Remove);
        }

        data.frame_count += 1;
        let elapsed = data.start.elapsed().as_secs_f32();

        if data.frame_count % 30 == 0 {
            eprintln!(
                "[drm-pageflip] 帧 {} / {} | 已用时 {:.1}s",
                data.frame_count, data.max_frames, elapsed
            );
        }

        // 达到目标帧数或超时，退出
        if data.frame_count >= data.max_frames || elapsed > 15.0 {
            eprintln!(
                "[drm-pageflip] 退出条件满足（帧 {} / {:.1}s），结束循环",
                data.frame_count, elapsed
            );
            data.done = true;
            return Ok(PostAction::Remove);
        }

        // 渲染下一帧
        match build_animation_frame_rgba(&mut data.renderer, data.width, data.height, elapsed) {
            Ok(rgba) => {
                if let Err(e) = data.backend.queue_flip(&rgba) {
                    data.error = Some(format!("queue_flip 失败: {e}"));
                    data.done = true;
                    return Ok(PostAction::Remove);
                }
            }
            Err(e) => {
                data.error = Some(format!("渲染失败: {e}"));
                data.done = true;
                return Ok(PostAction::Remove);
            }
        }

        Ok(PostAction::Continue)
    })?;

    eprintln!("[drm-pageflip] calloop 事件源注册成功，进入主循环...");

    // ── Step 7: 主循环 ───────────────────────────────────────────────────────────
    // dispatch(timeout, data) — 每次最多等 16ms（约 60Hz 节拍），持续到 done
    while !app_data.done {
        event_loop.dispatch(Duration::from_millis(16), &mut app_data)?;
    }

    // 检查是否有错误
    if let Some(err) = app_data.error.take() {
        return Err(err.into());
    }

    eprintln!(
        "[drm-pageflip] === 完成 === 共渲染 {} 帧，用时 {:.1}s",
        app_data.frame_count,
        app_data.start.elapsed().as_secs_f32()
    );

    // AppData drop → DrmBackend drop → 清理双 fb/buf + 归还 DRM master
    Ok(())
}

/// 构建动画帧 RGBA 像素数组。
///
/// 动画效果：深紫背景 + 白色圆角卡片（静态）+ teal 色块从左向右横移（t 秒驱动）。
/// 肉眼可见移动，验证 page-flip 连续刷新工作。
///
/// 直接调用 VelloRenderer::render_external_scene_rgba()。
#[cfg(target_os = "linux")]
fn build_animation_frame_rgba(
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    width: u32,
    height: u32,
    t: f32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use vello::kurbo::{Affine, Circle, Rect, RoundedRect};
    use vello::peniko::{Color, Fill};

    let fw = width as f64;
    let fh = height as f64;

    let mut scene = vello::Scene::new();

    // 深紫背景（AgentX 品牌色）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(40, 14, 96, 255),
        None,
        &Rect::new(0.0, 0.0, fw, fh),
    );

    // 白色圆角卡片（静态，中央）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 255, 255, 240),
        None,
        &RoundedRect::new(fw * 0.15, fh * 0.25, fw * 0.85, fh * 0.75, 28.0),
    );

    // 动画色块：teal 条，随 t 从左向右移动（周期 8s 往返）
    // x_phase: 0.0 → 1.0 → 0.0 往返
    let cycle = 8.0f64;
    let phase = ((t as f64) % cycle) / cycle; // 0.0..1.0
    // 0.0→0.5 向右，0.5→1.0 向左（绝对 |2*phase - 1|）
    let x_frac = if phase < 0.5 {
        phase * 2.0
    } else {
        (1.0 - phase) * 2.0
    };
    // 色块宽度 = 屏宽 * 0.15，在卡片内横移
    let bar_w = fw * 0.15;
    let card_inner_w = fw * 0.70 - bar_w; // 卡片内可移动范围
    let bar_x = fw * 0.15 + x_frac * card_inner_w;
    let bar_y0 = fh * 0.55;
    let bar_y1 = fh * 0.62;

    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(27, 122, 140, 255), // teal #1B7A8C
        None,
        &Rect::new(bar_x, bar_y0, bar_x + bar_w, bar_y1),
    );

    // 紫色进度圆（左上角进度指示，随帧推进缩放）
    let progress_r = 40.0 + 20.0 * (t as f64 * 2.0).sin().abs();
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(107, 63, 160, 200), // purple #6B3FA0
        None,
        &Circle::new((fw * 0.25, fh * 0.42), progress_r),
    );

    // 渲染 → RGBA 回读
    let rgba = renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| format!("render_external_scene_rgba 失败: {e}"))?;

    Ok(rgba)
}
