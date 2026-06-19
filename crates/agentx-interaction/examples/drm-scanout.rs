//! drm-scanout — DRM/KMS direct scanout to physical display (Linux + NVIDIA RTX3060)
//!
//! Phase: T-graphical-0
//! Strategy:
//!   1. Open /dev/dri/card0 via libseat (seatd) → gets DRM master
//!   2. Enumerate connectors → find Connected DisplayPort 3440x1440
//!   3. Create dumb buffer (XRGB8888) — NVIDIA DRM: DUMB_BUFFER=1 confirmed
//!   4. Render vello scene via wgpu NVIDIA Vulkan → readback RGBA pixels
//!   5. Blit RGBA → XRGB8888 into mmap'd dumb buffer
//!   6. DRM modeset (set_crtc) → frame on physical screen
//!   7. Hold 180s, then cleanup

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("drm-scanout is Linux-only");
}

#[cfg(target_os = "linux")]
fn main() {
    eprintln!("[drm-scanout] T-graphical-0 DRM scanout starting...");
    eprintln!("[drm-scanout] Target: NVIDIA RTX3060 / /dev/dri/card0 / DisplayPort 3440x1440");

    if let Err(e) = run() {
        eprintln!("[drm-scanout] FATAL: {}", e);
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use drm::buffer::{Buffer, DrmFourcc};
    use drm::control::{connector, Device as ControlDevice, ModeTypeFlags};

    // ── Step 1: Open libseat session ─────────────────────────────────────────
    eprintln!("[drm-scanout] Opening libseat session...");
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);

    let mut seat = libseat::Seat::open(move |_seat_ref, event| match event {
        libseat::SeatEvent::Enable => {
            eprintln!("[drm-scanout] Seat enabled");
            let _ = tx.send(());
        }
        libseat::SeatEvent::Disable => {
            eprintln!("[drm-scanout] Seat disabled");
        }
    })?;

    // Dispatch until seat-enabled event arrives
    for _ in 0..30 {
        seat.dispatch(200)?;
        if rx.try_recv().is_ok() {
            break;
        }
    }
    eprintln!("[drm-scanout] Seat ready");

    // ── Step 2: Open DRM device via seat ─────────────────────────────────────
    let drm_dev = seat.open_device(&"/dev/dri/card0")?;
    eprintln!(
        "[drm-scanout] DRM device opened via libseat: fd={}",
        drm_dev.as_fd().as_raw_fd()
    );

    // Duplicate fd so we can wrap it in an owned type (libseat keeps its own reference)
    let owned_fd: OwnedFd = unsafe {
        let raw = libc::dup(drm_dev.as_fd().as_raw_fd());
        if raw < 0 {
            return Err(format!(
                "dup failed: {}",
                std::io::Error::last_os_error()
            )
            .into());
        }
        OwnedFd::from_raw_fd(raw)
    };

    // ── Step 3: Wrap fd for drm crate ─────────────────────────────────────────
    struct Card(OwnedFd);

    impl AsFd for Card {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
    }
    impl drm::Device for Card {}
    impl drm::control::Device for Card {}

    let card = Card(owned_fd);

    // ── Step 4: Enumerate DRM resources ──────────────────────────────────────
    let res = card.resource_handles()?;
    eprintln!(
        "[drm-scanout] Resources: {} connectors, {} CRTCs, {} encoders",
        res.connectors().len(),
        res.crtcs().len(),
        res.encoders().len()
    );

    let mut chosen_conn = None;
    let mut chosen_mode = None;

    for &conn_h in res.connectors() {
        let conn = card.get_connector(conn_h, true)?;
        eprintln!(
            "[drm-scanout] Connector {:?}: state={:?}, {} modes",
            conn_h,
            conn.state(),
            conn.modes().len()
        );

        if conn.state() == connector::State::Connected && !conn.modes().is_empty() {
            let modes = conn.modes();
            for m in modes {
                eprintln!(
                    "  mode: {}x{}@{} type={:?}",
                    m.size().0,
                    m.size().1,
                    m.vrefresh(),
                    m.mode_type()
                );
            }

            // Pick PREFERRED type; fallback to largest resolution; fallback to first
            let mode = modes
                .iter()
                .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
                .or_else(|| {
                    modes
                        .iter()
                        .max_by_key(|m| m.size().0 as u64 * m.size().1 as u64)
                })
                .copied();

            if let Some(m) = mode {
                eprintln!(
                    "[drm-scanout] Selected connector {:?} mode {}x{}@{}",
                    conn_h,
                    m.size().0,
                    m.size().1,
                    m.vrefresh()
                );
                chosen_conn = Some(conn_h);
                chosen_mode = Some(m);
                break;
            }
        }
    }

    let conn_handle = chosen_conn.ok_or("No connected connector found")?;
    let mode = chosen_mode.ok_or("No display mode available")?;
    let (w, h) = (mode.size().0 as u32, mode.size().1 as u32);
    eprintln!("[drm-scanout] Display: {}x{}@{}", w, h, mode.vrefresh());

    // ── Step 5: Find encoder + CRTC ──────────────────────────────────────────
    let conn_info = card.get_connector(conn_handle, false)?;

    // Try current encoder's CRTC first; then walk all encoders and use filter_crtcs
    let crtc_h = conn_info
        .current_encoder()
        .and_then(|enc_h| card.get_encoder(enc_h).ok()?.crtc())
        .or_else(|| {
            for &enc_h in conn_info.encoders() {
                if let Ok(enc) = card.get_encoder(enc_h) {
                    let compatible = res.filter_crtcs(enc.possible_crtcs());
                    if let Some(&crtc) = compatible.first() {
                        return Some(crtc);
                    }
                }
            }
            None
        })
        .ok_or("No compatible CRTC for connector")?;

    eprintln!("[drm-scanout] Using CRTC: {:?}", crtc_h);

    // ── Step 6: Create dumb buffer ────────────────────────────────────────────
    eprintln!("[drm-scanout] Creating dumb buffer {}x{} XRGB8888...", w, h);
    let mut db = card.create_dumb_buffer((w, h), DrmFourcc::Xrgb8888, 32)?;
    eprintln!(
        "[drm-scanout] Dumb buffer: handle={:?} pitch={}",
        db.handle(),
        db.pitch()
    );

    // ── Step 7: Create framebuffer ────────────────────────────────────────────
    let fb = card.add_framebuffer(&db, 24, 32)?;
    eprintln!("[drm-scanout] Framebuffer: {:?}", fb);

    // ── Step 8: Render vello scene (wgpu NVIDIA Vulkan) ───────────────────────
    eprintln!(
        "[drm-scanout] Rendering {}x{} scene (NVIDIA Vulkan + vello)...",
        w, h
    );
    let pixels = render_vello(w, h)?;
    eprintln!("[drm-scanout] Rendered {} pixels", pixels.len() / 4);

    let cx_idx = (h as usize / 2 * w as usize + w as usize / 2) * 4;
    eprintln!(
        "[drm-scanout] Center pixel RGBA=({},{},{},{})",
        pixels[cx_idx],
        pixels[cx_idx + 1],
        pixels[cx_idx + 2],
        pixels[cx_idx + 3]
    );

    // Evidence PNG (readback before scanout)
    save_png(&pixels, w, h, "/tmp/agentx-scanout.png")?;
    eprintln!("[drm-scanout] Evidence PNG: /tmp/agentx-scanout.png");

    // ── Step 9: Blit RGBA → XRGB8888 into dumb buffer ────────────────────────
    eprintln!("[drm-scanout] Blitting pixels into dumb buffer...");
    {
        let pitch = db.pitch() as usize;
        let mut mapping = card.map_dumb_buffer(&mut db)?;
        let buf: &mut [u8] = mapping.as_mut();
        for y in 0..h as usize {
            for x in 0..w as usize {
                let src = (y * w as usize + x) * 4;
                let dst = y * pitch + x * 4;
                // wgpu RGBA → DRM XRGB8888 little-endian (B, G, R, X)
                buf[dst] = pixels[src + 2]; // B
                buf[dst + 1] = pixels[src + 1]; // G
                buf[dst + 2] = pixels[src]; // R
                buf[dst + 3] = 0xFF; // X (padding)
            }
        }
    }
    eprintln!("[drm-scanout] Blit complete");

    // ── Step 10: DRM modeset (set_crtc) ──────────────────────────────────────
    eprintln!("[drm-scanout] === set_crtc: DRM modeset ===");
    card.set_crtc(crtc_h, Some(fb), (0, 0), &[conn_handle], Some(mode))?;
    eprintln!("[drm-scanout] >>> SET_CRTC SUCCESS — FRAME ON PHYSICAL SCREEN <<<");
    eprintln!("[drm-scanout] Connector: {:?}", conn_handle);
    eprintln!("[drm-scanout] CRTC:      {:?}", crtc_h);
    eprintln!("[drm-scanout] Mode:      {}x{}@{}", w, h, mode.vrefresh());
    eprintln!("[drm-scanout] FB:        {:?}", fb);

    // ── Step 11: Hold 180s for observation ───────────────────────────────────
    eprintln!("[drm-scanout] Holding 180s — observe physical screen now...");
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(180) {
        std::thread::sleep(std::time::Duration::from_secs(15));
        eprintln!(
            "[drm-scanout] {}s / 180s — display active",
            start.elapsed().as_secs()
        );
    }

    // ── Cleanup ───────────────────────────────────────────────────────────────
    eprintln!("[drm-scanout] Cleanup...");
    card.destroy_framebuffer(fb)?;
    card.destroy_dumb_buffer(db)?;
    // seat and drm_dev drop here, releasing DRM master
    eprintln!("[drm-scanout] Done.");
    Ok(())
}

#[cfg(target_os = "linux")]
fn render_vello(width: u32, height: u32) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    pollster::block_on(render_vello_async(width, height))
}

#[cfg(target_os = "linux")]
async fn render_vello_async(
    width: u32,
    height: u32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use wgpu::Backends;

    // Force Vulkan backend
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);

    // Enumerate adapters (wgpu 29: returns Future)
    let adapters = instance.enumerate_adapters(Backends::VULKAN).await;
    for a in &adapters {
        let i = a.get_info();
        eprintln!(
            "[drm-scanout]   wgpu adapter: {} (type={:?})",
            i.name, i.device_type
        );
    }

    // Prefer discrete GPU (NVIDIA)
    let adapter = adapters
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .ok_or("No discrete GPU (NVIDIA) adapter found")?;

    let info = adapter.get_info();
    eprintln!(
        "[drm-scanout] GPU: {} driver={} backend={:?}",
        info.name, info.driver, info.backend
    );

    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("drm-scanout"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: Default::default(),
            experimental_features: Default::default(),
            trace: Default::default(),
        })
        .await?;

    let mut renderer = vello::Renderer::new(
        &device,
        vello::RendererOptions {
            use_cpu: false,
            antialiasing_support: vello::AaSupport::area_only(),
            num_init_threads: std::num::NonZeroUsize::new(1),
            pipeline_cache: None,
        },
    )
    .map_err(|e| format!("vello Renderer::new: {}", e))?;

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scanout_target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());

    // Build AgentX UI vello scene
    let mut scene = vello::Scene::new();
    let (fw, fh) = (width as f64, height as f64);

    // Deep purple background
    scene.fill(
        vello::peniko::Fill::NonZero,
        vello::kurbo::Affine::IDENTITY,
        vello::peniko::Color::from_rgba8(40, 14, 96, 255),
        None,
        &vello::kurbo::Rect::new(0., 0., fw, fh),
    );
    // White rounded card
    scene.fill(
        vello::peniko::Fill::NonZero,
        vello::kurbo::Affine::IDENTITY,
        vello::peniko::Color::from_rgba8(255, 255, 255, 245),
        None,
        &vello::kurbo::RoundedRect::new(fw * 0.15, fh * 0.3, fw * 0.85, fh * 0.7, 28.),
    );
    // Teal accent bar
    scene.fill(
        vello::peniko::Fill::NonZero,
        vello::kurbo::Affine::IDENTITY,
        vello::peniko::Color::from_rgba8(27, 122, 140, 255),
        None,
        &vello::kurbo::Rect::new(fw * 0.15, fh * 0.7, fw * 0.55, fh * 0.745),
    );
    // Purple badge circle
    scene.fill(
        vello::peniko::Fill::NonZero,
        vello::kurbo::Affine::IDENTITY,
        vello::peniko::Color::from_rgba8(107, 63, 160, 210),
        None,
        &vello::kurbo::Circle::new((fw / 2., fh / 2.), 90.),
    );
    // Inner highlight
    scene.fill(
        vello::peniko::Fill::NonZero,
        vello::kurbo::Affine::IDENTITY,
        vello::peniko::Color::from_rgba8(255, 255, 255, 80),
        None,
        &vello::kurbo::Circle::new((fw / 2., fh / 2.), 50.),
    );

    renderer
        .render_to_texture(
            &device,
            &queue,
            &mut scene,
            &view,
            &vello::RenderParams {
                base_color: vello::peniko::Color::from_rgba8(0, 0, 0, 255),
                width,
                height,
                antialiasing_method: vello::AaConfig::Area,
            },
        )
        .map_err(|e| format!("vello render: {}", e))?;

    // Pixel readback (wgpu 29 TexelCopy API)
    let bpr_raw = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let bpr = (bpr_raw + align - 1) / align * align;

    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (bpr * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(std::iter::once(enc.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        tx.send(r).unwrap();
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .map_err(|e| format!("device poll: {}", e))?;
    rx.recv().unwrap()?;

    let data = slice.get_mapped_range();
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        let s = (row * bpr) as usize;
        pixels.extend_from_slice(&data[s..s + (width * 4) as usize]);
    }
    drop(data);
    readback.unmap();
    Ok(pixels)
}

#[cfg(target_os = "linux")]
fn save_png(
    pixels: &[u8],
    width: u32,
    height: u32,
    path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let f = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(f, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header()?;
    w.write_image_data(pixels)?;
    Ok(())
}
