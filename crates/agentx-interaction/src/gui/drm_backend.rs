//! DRM/KMS 直显后端（Linux-only · 裸 drm0.15 + libseat0.2）
//!
//! 将 examples/drm-scanout.rs 的已验证真实现重构为可复用 struct。
//! WP-2A：单帧 scanout 直显路径（libseat → DRM master → dumb buffer → set_crtc）。
//! WP-2B：双缓冲 page-flip 事件循环（calloop 0.13 驱动，连续帧）。
//! WP-2C（批次2C 重构）：seat 改为共享 GuiSession，DrmBackend 不再自持 seat。
//!
//! 不依赖 smithay / gbm — 纯 drm 0.15 + libseat 0.2 + calloop 0.13，
//! 与 VelloRenderer（wgpu）解耦。
//!
//! 施工阶段：WP-2A（DrmBackend 真实现）+ WP-2B（page-flip 事件循环）
//!            + WP-2C（seat 共享·接 GuiSession）
//! 蓝本验证：examples/drm-scanout.rs（473行，宇 Linux 真上屏通过）

use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

use drm::buffer::{Buffer as DrmBuffer, DrmFourcc};
use drm::control::{connector, Device as ControlDevice, Event, ModeTypeFlags, PageFlipFlags};

use super::{GuiError, GuiResult};
use super::session::GuiSession;

// ─── 内部 Card 包装（drm crate 要求 AsFd + drm::Device + control::Device）──────

struct Card(OwnedFd);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

// ─── 双缓冲帧结构体 ─────────────────────────────────────────────────────────────

/// 单帧缓冲（dumb buffer + framebuffer handle）
struct FrameBuffer {
    dumb_buf: drm::control::dumbbuffer::DumbBuffer,
    fb: drm::control::framebuffer::Handle,
}

// ─── DrmBackend ──────────────────────────────────────────────────────────────

/// DRM/KMS 直显后端。
///
/// WP-2B 新增：双缓冲（frames[0]/frames[1]）+ page-flip 连续刷新支持。
/// WP-2C 重构：seat 由外部共享 GuiSession 持有，DrmBackend 不再自创 seat。
///
/// 持有 DRM Card fd、已选 connector/crtc/mode 及
/// 两个 dumb buffer + framebuffer（双缓冲交替），对外暴露：
/// - `open(&mut session)` — 初始化（接受共享 GuiSession）
/// - `dimensions()`       — 分辨率
/// - `present()`          — 首帧 set_crtc（建立 modeset）
/// - `queue_flip()`       — blit 到 back buffer → DRM page_flip 提交
/// - `handle_flip_events()` — 读 DRM 事件 → 交换 front/back
/// - `card_raw_fd()`      — 返回 DRM card 的原始 fd（供 calloop 注册）
/// - `flip_pending()`     — 是否有 flip 在途
/// - `Drop`               — cleanup（fb + buf；seat 由 GuiSession 归还，不在此 drop）
///
/// 整文件位于 `#[cfg(target_os = "linux")]` 门控模块内（mod.rs 已声明），
/// macOS cargo check 完全跳过。
pub struct DrmBackend {
    /// libseat 返回的 DRM 设备描述符（逻辑上被 card 借用，需保活）
    _drm_dev: libseat::Device,
    /// drm crate 包装的 Card（含 OwnedFd dup）
    card: Card,
    /// 已选 connector handle
    conn_handle: drm::control::connector::Handle,
    /// 已选 CRTC handle
    crtc_handle: drm::control::crtc::Handle,
    /// 已选显示模式（分辨率 + 刷新率）
    mode: drm::control::Mode,
    /// 双缓冲帧数组：[0] = 初始 front，[1] = 初始 back
    frames: [FrameBuffer; 2],
    /// 当前 front buffer 索引（0 或 1）；back = 1 - front_idx
    front_idx: usize,
    /// 是否有 page-flip 请求在途（避免重复提交）
    flip_pending: bool,
    /// 是否已完成首帧 set_crtc（建立 modeset）
    modeset_done: bool,
}

impl DrmBackend {
    /// 初始化 DRM 后端（双缓冲）。
    ///
    /// 接受已激活的共享 GuiSession（不再自创 seat）。
    ///
    /// 步骤（与 drm-scanout.rs 1:1 对应，新增第二块 dumb buffer）：
    /// 1. session.open_device("/dev/dri/card0") 拿 DRM master（经共享 seat）
    /// 2. dup fd → Card（drm crate 包装）
    /// 3. 枚举 connectors，选 Connected + PREFERRED mode（回落最大分辨率/首个）
    /// 4. 选 encoder → CRTC
    /// 5. create_dumb_buffer × 2 + add_framebuffer × 2（双缓冲）
    pub fn open(session: &mut GuiSession) -> GuiResult<Self> {
        // ── Step 1: open DRM device via shared session ───────────────────────
        let drm_dev = session.open_device(std::path::Path::new("/dev/dri/card0"))?;

        // ── Step 2: dup fd → Card ────────────────────────────────────────────
        let owned_fd: OwnedFd = unsafe {
            let raw = libc::dup(drm_dev.as_fd().as_raw_fd());
            if raw < 0 {
                return Err(GuiError::DrmInit(format!(
                    "dup(drm_dev.fd) 失败: {}",
                    std::io::Error::last_os_error()
                )));
            }
            OwnedFd::from_raw_fd(raw)
        };
        let card = Card(owned_fd);

        // ── Step 3: 枚举 connectors，选 Connected + mode ─────────────────────
        let res = card
            .resource_handles()
            .map_err(|e| GuiError::DrmInit(format!("resource_handles 失败: {e}")))?;

        let mut chosen_conn: Option<drm::control::connector::Handle> = None;
        let mut chosen_mode: Option<drm::control::Mode> = None;

        for &conn_h in res.connectors() {
            let conn = card
                .get_connector(conn_h, true)
                .map_err(|e| GuiError::DrmInit(format!("get_connector 失败: {e}")))?;

            if conn.state() == connector::State::Connected && !conn.modes().is_empty() {
                let modes = conn.modes();
                // PREFERRED → 最大分辨率 → 第一个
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
                    chosen_conn = Some(conn_h);
                    chosen_mode = Some(m);
                    break;
                }
            }
        }

        let conn_handle = chosen_conn
            .ok_or_else(|| GuiError::DrmInit("未找到已连接的 connector".into()))?;
        let mode =
            chosen_mode.ok_or_else(|| GuiError::DrmInit("无可用显示模式".into()))?;
        let (w, h) = (mode.size().0 as u32, mode.size().1 as u32);

        // ── Step 4: 选 encoder → CRTC ────────────────────────────────────────
        let conn_info = card
            .get_connector(conn_handle, false)
            .map_err(|e| GuiError::DrmInit(format!("get_connector(详情) 失败: {e}")))?;

        let crtc_handle = conn_info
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
            .ok_or_else(|| GuiError::DrmInit("connector 无兼容 CRTC".into()))?;

        // ── Step 5: 双缓冲 dumb buffer + framebuffer ─────────────────────────
        let dumb_buf0 = card
            .create_dumb_buffer((w, h), DrmFourcc::Xrgb8888, 32)
            .map_err(|e| GuiError::DrmInit(format!("create_dumb_buffer[0] 失败: {e}")))?;
        let fb0 = card
            .add_framebuffer(&dumb_buf0, 24, 32)
            .map_err(|e| GuiError::DrmInit(format!("add_framebuffer[0] 失败: {e}")))?;

        let dumb_buf1 = card
            .create_dumb_buffer((w, h), DrmFourcc::Xrgb8888, 32)
            .map_err(|e| GuiError::DrmInit(format!("create_dumb_buffer[1] 失败: {e}")))?;
        let fb1 = card
            .add_framebuffer(&dumb_buf1, 24, 32)
            .map_err(|e| GuiError::DrmInit(format!("add_framebuffer[1] 失败: {e}")))?;

        Ok(Self {
            _drm_dev: drm_dev,
            card,
            conn_handle,
            crtc_handle,
            mode,
            frames: [
                FrameBuffer { dumb_buf: dumb_buf0, fb: fb0 },
                FrameBuffer { dumb_buf: dumb_buf1, fb: fb1 },
            ],
            front_idx: 0,
            flip_pending: false,
            modeset_done: false,
        })
    }

    /// 返回当前选定显示模式的分辨率 `(width, height)`，供渲染器分配纹理用。
    pub fn dimensions(&self) -> (u32, u32) {
        let (w, h) = self.mode.size();
        (w as u32, h as u32)
    }

    /// 返回当前是否有 page-flip 在途（供事件循环决策）。
    pub fn flip_pending(&self) -> bool {
        self.flip_pending
    }

    /// 返回 DRM card 文件描述符的原始 fd 值（供 calloop Generic 事件源注册）。
    ///
    /// 调用方负责确保 DrmBackend 的生命周期覆盖 calloop 注册期间。
    pub fn card_raw_fd(&self) -> std::os::unix::io::RawFd {
        self.card.as_fd().as_raw_fd()
    }

    /// 首帧路径：blit RGBA → back buffer，然后 set_crtc 建立 modeset 并上屏。
    ///
    /// 只在第一帧调用一次（建立 DRM 显示模式）；后续帧用 `queue_flip`。
    /// - `rgba`：长度必须 == `width * height * 4`（RGBA8888，wgpu readback 格式）
    pub fn present(&mut self, rgba: &[u8]) -> GuiResult<()> {
        let (w, h) = self.dimensions();
        self.validate_rgba_len(rgba, w, h)?;

        // blit 到当前 front buffer（首帧直接写 front）
        self.blit_rgba_to_frame(rgba, self.front_idx, w, h)?;

        let front_fb = self.frames[self.front_idx].fb;

        // DRM modeset — set_crtc（建立显示模式，首帧必须）
        self.card
            .set_crtc(
                self.crtc_handle,
                Some(front_fb),
                (0, 0),
                &[self.conn_handle],
                Some(self.mode),
            )
            .map_err(|e| GuiError::DrmInit(format!("set_crtc 失败: {e}")))?;

        self.modeset_done = true;
        Ok(())
    }

    /// page-flip 提交：blit RGBA → back buffer → 调用 DRM page_flip。
    ///
    /// - `rgba`：长度必须 == `width * height * 4`
    /// - 若 `flip_pending` 为 true（上一次 flip 未完成），直接返回 Ok 跳过（丢帧）
    /// - 若尚未建立 modeset（首帧未调），先走 `present()` 建立 modeset 再 flip
    ///
    /// `page_flip` 签名（drm 0.15）：
    /// ```text
    /// fn page_flip(
    ///     &self,
    ///     handle: crtc::Handle,
    ///     framebuffer: framebuffer::Handle,
    ///     flags: PageFlipFlags,
    ///     target_sequence: Option<PageFlipTarget>,
    /// ) -> Result<()>
    /// ```
    pub fn queue_flip(&mut self, rgba: &[u8]) -> GuiResult<()> {
        // 若有 flip 在途，丢帧等待完成
        if self.flip_pending {
            return Ok(());
        }

        let (w, h) = self.dimensions();
        self.validate_rgba_len(rgba, w, h)?;

        // 若未建立 modeset，先走首帧路径（建立 set_crtc）
        if !self.modeset_done {
            return self.present(rgba);
        }

        // blit 到 back buffer
        let back_idx = 1 - self.front_idx;
        self.blit_rgba_to_frame(rgba, back_idx, w, h)?;

        let back_fb = self.frames[back_idx].fb;

        // 提交 page-flip（请求 vblank 事件，让 receive_events 收到完成通知）
        // PageFlipFlags::EVENT = DRM_MODE_PAGE_FLIP_EVENT（flip 完成时发 DRM 事件）
        self.card
            .page_flip(
                self.crtc_handle,
                back_fb,
                PageFlipFlags::EVENT,
                None, // target_sequence = None（立即 flip，不指定 vblank 目标）
            )
            .map_err(|e| GuiError::DrmInit(format!("page_flip 失败: {e}")))?;

        self.flip_pending = true;
        Ok(())
    }

    /// 读取 DRM 事件并处理 page-flip 完成通知。
    ///
    /// 在 calloop 回调内（DRM fd 可读时）调用此方法。
    /// 匹配 `Event::PageFlip` → 交换 front/back，清除 `flip_pending`。
    ///
    /// `receive_events` 签名（drm 0.15）：
    /// ```text
    /// fn receive_events(&self) -> Result<Events>
    /// where Self: Sized
    /// ```
    /// 返回的 `Events` 实现 `Iterator<Item = Event>`。
    /// `Event` 枚举变体：`Vblank(VblankEvent)` / `PageFlip(PageFlipEvent)` / `Unknown(Vec<u8>)`。
    /// `PageFlipEvent` 字段：`frame: u32`, `duration: Duration`, `crtc: crtc::Handle`。
    pub fn handle_flip_events(&mut self) -> GuiResult<()> {
        let events = self
            .card
            .receive_events()
            .map_err(|e| GuiError::DrmInit(format!("receive_events 失败: {e}")))?;

        for event in events {
            if let Event::PageFlip(pf) = event {
                // 核对是我们的 CRTC（单 CRTC 场景下永远匹配，防御性检查）
                if pf.crtc == self.crtc_handle {
                    // 交换 front/back
                    self.front_idx = 1 - self.front_idx;
                    self.flip_pending = false;
                }
            }
        }
        Ok(())
    }

    // ─── 内部工具方法 ─────────────────────────────────────────────────────────

    fn validate_rgba_len(&self, rgba: &[u8], w: u32, h: u32) -> GuiResult<()> {
        let expected = (w * h * 4) as usize;
        if rgba.len() != expected {
            return Err(GuiError::DrmInit(format!(
                "RGBA 切片长度 {} != 期望 {} ({}×{}×4)",
                rgba.len(), expected, w, h
            )));
        }
        Ok(())
    }

    /// 将 RGBA 像素 blit 到指定帧缓冲索引（RGBA→XRGB8888 little-endian）。
    fn blit_rgba_to_frame(&mut self, rgba: &[u8], idx: usize, w: u32, h: u32) -> GuiResult<()> {
        let pitch = self.frames[idx].dumb_buf.pitch() as usize;
        let mut mapping = self
            .card
            .map_dumb_buffer(&mut self.frames[idx].dumb_buf)
            .map_err(|e| GuiError::DrmInit(format!("map_dumb_buffer[{idx}] 失败: {e}")))?;
        let buf: &mut [u8] = mapping.as_mut();
        for y in 0..h as usize {
            for x in 0..w as usize {
                let src = (y * w as usize + x) * 4;
                let dst = y * pitch + x * 4;
                // wgpu RGBA → DRM XRGB8888 little-endian: B, G, R, X
                buf[dst]     = rgba[src + 2]; // B
                buf[dst + 1] = rgba[src + 1]; // G
                buf[dst + 2] = rgba[src];     // R
                buf[dst + 3] = 0xFF;          // X（padding）
            }
        }
        Ok(()) // mapping drop → 解除 mmap
    }
}

impl Drop for DrmBackend {
    /// 释放两个 framebuffer + 两个 dumb buffer。
    ///
    /// 注意：seat 不在此 drop——seat 由 GuiSession 持有，GuiSession drop 时
    /// libseat_close_seat 自动归还 DRM master 和所有设备权限。
    fn drop(&mut self) {
        // DumbBuffer 是 Copy（drm 0.15），可以直接 copy 出来调用 destroy。
        let _ = self.card.destroy_framebuffer(self.frames[0].fb);
        let _ = self.card.destroy_dumb_buffer(self.frames[0].dumb_buf);
        let _ = self.card.destroy_framebuffer(self.frames[1].fb);
        let _ = self.card.destroy_dumb_buffer(self.frames[1].dumb_buf);
        // seat 由外部 GuiSession 管理，不在此处 drop
    }
}
