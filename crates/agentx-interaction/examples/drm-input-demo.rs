//! drm-input-demo — 批次2C 键鼠输入验证（Linux-only）
//!
//! Phase: T-graphical WP-2C（libinput 键鼠输入）
//! 目标：鼠标动 → 屏上光标跟着动（肉眼可见），键盘按键打印 keycode。
//!
//! 架构：
//!   1. GuiSession::open()        — 共享 libseat session（seat0）
//!   2. DrmBackend::open(&mut session) — DRM master（经共享 seat）
//!   3. VelloRenderer::new()      — wgpu Vulkan + vello 渲染器
//!   4. InputBackend::new(&mut session) — libinput udev 后端（经共享 seat 打开设备）
//!   5. 首帧 render + present()   — 建立 DRM modeset
//!   6. calloop EventLoop — 注册三个 fd 源：
//!        • DRM card fd  → handle_flip_events → 渲染下一帧 → queue_flip
//!        • libinput fd  → input.dispatch()   → 更新 cursor / 打印键码
//!        • libseat fd   → session.dispatch(0) → 处理 seat 内部消息
//!   7. 运行约 20s 或按 Esc（keycode=1）退出，干净归还所有资源。
//!
//! 渲染内容：
//!   - 深紫背景 + 白色圆角卡片（静态，与 drm-pageflip 一致）
//!   - 光标：在 cursor_x/cursor_y 处画一个 ~20×20px teal 实心方块
//!
//! 运行（宇 Linux，seatd 服务 + NVIDIA RTX3060 + 真实显示器）：
//!   cargo run --example drm-input-demo -p agentx-interaction
//!
//! calloop 0.13 API：
//!   EventLoop::<Data>::try_new()
//!   Generic::new(file, Interest, Mode)
//!   handle.insert_source(source, callback)
//!   event_loop.dispatch(timeout, &mut data)

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("drm-input-demo is Linux-only");
}

#[cfg(target_os = "linux")]
fn main() {
    eprintln!("[drm-input-demo] WP-2C libinput 键鼠输入验证 starting...");
    eprintln!("[drm-input-demo] 目标：鼠标动→光标动·键盘按键→打印 keycode·Esc 退出");

    if let Err(e) = run() {
        eprintln!("[drm-input-demo] FATAL: {}", e);
        std::process::exit(1);
    }
    eprintln!("[drm-input-demo] Done. 所有资源已归还。");
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use agentx_interaction::gui::drm_backend::DrmBackend;
    use agentx_interaction::gui::input::{InputBackend, InputEvent};
    use agentx_interaction::gui::render::{ShellState, VelloRenderer};
    use agentx_interaction::gui::session::GuiSession;

    use calloop::generic::Generic;
    use calloop::{EventLoop, Interest, Mode, PostAction};
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
    use std::time::{Duration, Instant};

    // KEY_ESC = Linux keycode 1
    const KEY_ESC: u32 = 1;
    // 运行上限（秒）
    const MAX_SECS: f32 = 20.0;

    // ── Step 1: 共享 GuiSession ────────────────────────────────────────────────
    eprintln!("[drm-input-demo] 初始化 GuiSession（libseat seat0）...");
    // Box 堆分配固定 GuiSession 地址：InputBackend 的 SeatInterface 持有指向
    // GuiSession 的裸指针（close_restricted 退出时解引用）。session 后续 move 进
    // AppData，若栈分配则地址变化→裸指针悬空 UB。Box move 只搬指针、堆地址不变。
    let mut session = Box::new(GuiSession::open()?);
    eprintln!("[drm-input-demo] GuiSession 就绪");

    // ── Step 2: DrmBackend（经共享 session）───────────────────────────────────
    eprintln!("[drm-input-demo] 初始化 DrmBackend（/dev/dri/card0）...");
    let mut backend = DrmBackend::open(&mut *session)?;
    let (w, h) = backend.dimensions();
    eprintln!("[drm-input-demo] 显示分辨率: {}×{}", w, h);

    // ── Step 3: VelloRenderer ─────────────────────────────────────────────────
    eprintln!("[drm-input-demo] 初始化 VelloRenderer（wgpu Vulkan + vello）...");
    let mut renderer = VelloRenderer::new(w, h)?;
    eprintln!("[drm-input-demo] VelloRenderer 就绪");

    // ── Step 4: InputBackend（经共享 session · libinput udev）────────────────
    eprintln!("[drm-input-demo] 初始化 InputBackend（libinput udev seat0）...");
    // &mut *session：裸指针指向 Box 堆内容（稳定地址），而非栈上 Box 变量。
    let mut input_backend = InputBackend::new(&mut *session)?;
    eprintln!("[drm-input-demo] InputBackend 就绪");

    // ── ShellState（持有 cursor 位置）────────────────────────────────────────
    let mut shell = ShellState {
        cursor_x: (w / 2) as f64,
        cursor_y: (h / 2) as f64,
        firstboot_done: false,
    };

    // ── Step 5: 首帧渲染 + set_crtc（建立 DRM modeset）──────────────────────
    eprintln!("[drm-input-demo] 渲染首帧并建立 DRM modeset...");
    let first_frame = build_frame_rgba(&mut renderer, w, h, shell.cursor_x, shell.cursor_y)?;
    backend.present(&first_frame)?;
    eprintln!("[drm-input-demo] >>> set_crtc 成功 — 首帧上物理屏（光标在屏幕中央）<<<");

    // ── Step 6: calloop EventLoop ─────────────────────────────────────────────
    eprintln!("[drm-input-demo] 初始化 calloop EventLoop...");

    /// calloop 共享数据
    struct AppData {
        backend: DrmBackend,
        renderer: VelloRenderer,
        input: InputBackend,
        // Box：固定堆地址，保证 InputBackend.session_ptr 在 move 后仍有效。
        // drop 顺序（声明序）：backend→renderer→input→session，input 先于
        // session drop，close_restricted 解引用时 session 仍存活。
        session: Box<GuiSession>,
        shell: ShellState,
        width: u32,
        height: u32,
        start: Instant,
        done: bool,
        error: Option<String>,
        frame_count: u64,
    }

    let mut event_loop: EventLoop<AppData> = EventLoop::try_new()?;
    let loop_handle = event_loop.handle();

    // ── DRM fd 源 ─────────────────────────────────────────────────────────────
    // dup card fd（Generic 需要 OwnedFd ownership，实际读事件仍由 backend 对同底层 fd 完成）
    let card_fd_raw = backend.card_raw_fd();
    let drm_dup: OwnedFd = unsafe {
        let raw = libc::dup(card_fd_raw);
        if raw < 0 {
            return Err(format!("dup(card_fd) 失败: {}", std::io::Error::last_os_error()).into());
        }
        OwnedFd::from_raw_fd(raw)
    };
    let drm_source = Generic::new(drm_dup, Interest::READ, Mode::Level);

    // ── libinput fd 源 ────────────────────────────────────────────────────────
    let input_fd_raw = input_backend.as_raw_fd();
    let input_dup: OwnedFd = unsafe {
        let raw = libc::dup(input_fd_raw);
        if raw < 0 {
            return Err(format!("dup(input_fd) 失败: {}", std::io::Error::last_os_error()).into());
        }
        OwnedFd::from_raw_fd(raw)
    };
    let input_source = Generic::new(input_dup, Interest::READ, Mode::Level);

    // ── libseat fd 源 ─────────────────────────────────────────────────────────
    // 注意：session.seat_raw_fd() 需要 &mut self，需在移入 AppData 前先拿到 raw fd
    let seat_fd_raw = session.seat_raw_fd()?;
    let seat_dup: OwnedFd = unsafe {
        let raw = libc::dup(seat_fd_raw);
        if raw < 0 {
            return Err(format!("dup(seat_fd) 失败: {}", std::io::Error::last_os_error()).into());
        }
        OwnedFd::from_raw_fd(raw)
    };
    let seat_source = Generic::new(seat_dup, Interest::READ, Mode::Level);

    // ── AppData 组装（所有权移入）─────────────────────────────────────────────
    // 首次 queue_flip（触发事件循环第一次 DRM 事件）
    {
        let frame = build_frame_rgba(&mut renderer, w, h, shell.cursor_x, shell.cursor_y)?;
        backend.queue_flip(&frame)?;
    }

    let mut app_data = AppData {
        backend,
        renderer,
        input: input_backend,
        session,
        shell,
        width: w,
        height: h,
        start: Instant::now(),
        done: false,
        error: None,
        frame_count: 0,
    };

    // ── 注册 DRM 事件源 ───────────────────────────────────────────────────────
    loop_handle.insert_source(drm_source, |_ready, _fd, data: &mut AppData| {
        if let Err(e) = data.backend.handle_flip_events() {
            data.error = Some(format!("handle_flip_events 失败: {e}"));
            data.done = true;
            return Ok(PostAction::Remove);
        }

        data.frame_count += 1;
        let elapsed = data.start.elapsed().as_secs_f32();

        if elapsed >= MAX_SECS {
            eprintln!("[drm-input-demo] 运行 {:.1}s 到达上限，退出", elapsed);
            data.done = true;
            return Ok(PostAction::Remove);
        }

        if data.frame_count % 60 == 0 {
            eprintln!(
                "[drm-input-demo] 帧 {} | {:.1}s | 光标 ({:.0}, {:.0})",
                data.frame_count, elapsed, data.shell.cursor_x, data.shell.cursor_y
            );
        }

        // 渲染下一帧（含更新后的光标位置）
        match build_frame_rgba(
            &mut data.renderer,
            data.width,
            data.height,
            data.shell.cursor_x,
            data.shell.cursor_y,
        ) {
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

    // ── 注册 libinput 事件源 ──────────────────────────────────────────────────
    loop_handle.insert_source(input_source, |_ready, _fd, data: &mut AppData| {
        let events = data.input.dispatch();
        for ev in events {
            match ev {
                InputEvent::PointerMotion { dx, dy } => {
                    data.shell
                        .handle_pointer_motion(dx, dy, data.width, data.height);
                }
                InputEvent::PointerButton { button, pressed } => {
                    // BTN_LEFT=272, BTN_RIGHT=273, BTN_MIDDLE=274
                    if pressed {
                        eprintln!(
                            "[drm-input-demo] 按键 button={} ({})",
                            button,
                            match button {
                                272 => "BTN_LEFT",
                                273 => "BTN_RIGHT",
                                274 => "BTN_MIDDLE",
                                _ => "OTHER",
                            }
                        );
                    }
                }
                InputEvent::Keyboard { key, pressed } => {
                    if pressed {
                        eprintln!("[drm-input-demo] 键盘 keycode={}", key);
                        if key == KEY_ESC {
                            eprintln!("[drm-input-demo] Esc 检测到，请求退出");
                            data.done = true;
                        }
                    }
                }
            }
        }
        Ok(PostAction::Continue)
    })?;

    // ── 注册 libseat 事件源 ───────────────────────────────────────────────────
    loop_handle.insert_source(seat_source, |_ready, _fd, data: &mut AppData| {
        // 处理 seat session switch 等内部消息（非阻塞 dispatch）
        if let Err(e) = data.session.dispatch(0) {
            eprintln!("[drm-input-demo] seat dispatch 失败: {e}（非致命，继续）");
        }
        Ok(PostAction::Continue)
    })?;

    eprintln!("[drm-input-demo] 三个 fd 源注册完成，进入主循环...");
    eprintln!("[drm-input-demo] 移动鼠标可看到光标跟随；按任意键打印 keycode；Esc 退出");

    // ── Step 7: 主循环 ────────────────────────────────────────────────────────
    while !app_data.done {
        event_loop.dispatch(Duration::from_millis(8), &mut app_data)?;
    }

    if let Some(err) = app_data.error.take() {
        return Err(err.into());
    }

    eprintln!(
        "[drm-input-demo] === 完成 === 共渲染 {} 帧，用时 {:.1}s",
        app_data.frame_count,
        app_data.start.elapsed().as_secs_f32()
    );

    // AppData drop → DrmBackend drop（清理 fb/buf）→ GuiSession drop（归还 DRM master）
    Ok(())
}

/// 构建一帧 RGBA 像素数组（含光标）。
///
/// 内容：深紫背景 + 白色圆角卡片（静态）+ teal 光标方块（20×20px，跟随 cx/cy）。
#[cfg(target_os = "linux")]
fn build_frame_rgba(
    renderer: &mut agentx_interaction::gui::render::VelloRenderer,
    width: u32,
    height: u32,
    cx: f64,
    cy: f64,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use vello::kurbo::{Rect, RoundedRect};
    use vello::peniko::{Color, Fill};
    use vello::kurbo::Affine;

    let fw = width as f64;
    let fh = height as f64;

    let mut scene = vello::Scene::new();

    // 深紫背景（AgentX 品牌色 #280E60）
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
        Color::from_rgba8(255, 255, 255, 230),
        None,
        &RoundedRect::new(fw * 0.15, fh * 0.25, fw * 0.85, fh * 0.75, 28.0),
    );

    // 光标：teal 实心方块 20×20px，中心在 (cx, cy)
    const CURSOR_HALF: f64 = 10.0;
    let cx_clamped = cx.clamp(CURSOR_HALF, fw - CURSOR_HALF);
    let cy_clamped = cy.clamp(CURSOR_HALF, fh - CURSOR_HALF);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(27, 122, 140, 255), // teal #1B7A8C
        None,
        &Rect::new(
            cx_clamped - CURSOR_HALF,
            cy_clamped - CURSOR_HALF,
            cx_clamped + CURSOR_HALF,
            cy_clamped + CURSOR_HALF,
        ),
    );

    // 白色光标十字准星（可选·增强可见性）
    // 横线
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 255, 255, 220),
        None,
        &Rect::new(cx_clamped - CURSOR_HALF, cy_clamped - 1.0, cx_clamped + CURSOR_HALF, cy_clamped + 1.0),
    );
    // 竖线
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(255, 255, 255, 220),
        None,
        &Rect::new(cx_clamped - 1.0, cy_clamped - CURSOR_HALF, cx_clamped + 1.0, cy_clamped + CURSOR_HALF),
    );

    let rgba = renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| format!("render_external_scene_rgba 失败: {e}"))?;

    Ok(rgba)
}
