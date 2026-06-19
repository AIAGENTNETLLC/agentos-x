//! GuiSession — 共享 libseat session（批次2C·seat 共享层）
//!
//! 批次2A 中 libseat session 被 DrmBackend 独占。批次2C 引入 GuiSession
//! 作为 seat 的唯一持有者，DrmBackend 和 InputBackend 都通过它打开设备。
//!
//! 设计：
//!   - GuiSession 包装 libseat::Seat，内部持有所有通过 seat 打开的设备描述符。
//!   - DrmBackend::open(&mut session) 调用 session.open_device("/dev/dri/card0")。
//!   - InputBackend 的 LibinputInterface 实现通过裸指针调用 session.open_device。
//!   - Drop 时 GuiSession drop seat，自动归还 DRM master 和所有设备权限。
//!
//! 整文件位于 #[cfg(target_os = "linux")] 门控模块内。

use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, RawFd};

use super::{GuiError, GuiResult};

/// 共享 libseat session。
///
/// 单进程内唯一实例，持有 libseat::Seat，负责：
///   - 打开 seat（等待 SeatEvent::Enable）
///   - 代理 open_device / close_device（DRM + evdev 设备都经此权限通道）
///   - 暴露 seat fd（供 calloop 注册以驱动 seat 内部事件）
///   - dispatch（定期调用，处理 seat 内部消息）
pub struct GuiSession {
    seat: libseat::Seat,
}

impl GuiSession {
    /// 打开 libseat session，等待 SeatEvent::Enable。
    ///
    /// 内部最多 dispatch 30 × 200ms 等待 seat 激活。
    pub fn open() -> GuiResult<Self> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
        let mut seat = libseat::Seat::open(move |_seat_ref, event| match event {
            libseat::SeatEvent::Enable => {
                let _ = tx.send(());
            }
            libseat::SeatEvent::Disable => {}
        })
        .map_err(|e| GuiError::SeatInit(format!("libseat::Seat::open 失败: {e}")))?;

        for _ in 0..30 {
            seat.dispatch(200)
                .map_err(|e| GuiError::SeatInit(format!("seat.dispatch 失败: {e}")))?;
            if rx.try_recv().is_ok() {
                break;
            }
        }

        Ok(Self { seat })
    }

    /// 经 libseat 权限通道打开一个设备（DRM card / evdev input device）。
    ///
    /// 返回的 libseat::Device 包含 fd 和设备 id，调用方负责保活（Drop 时自动 close）。
    pub fn open_device(&mut self, path: &std::path::Path) -> GuiResult<libseat::Device> {
        self.seat
            .open_device(&path)
            .map_err(|e| GuiError::SeatInit(format!("seat.open_device({:?}) 失败: {e}", path)))
    }

    /// 关闭设备（归还 seat 权限）。
    pub fn close_device(&mut self, device: libseat::Device) -> GuiResult<()> {
        self.seat
            .close_device(device)
            .map_err(|e| GuiError::SeatInit(format!("seat.close_device 失败: {e}")))
    }

    /// 读取并分发 seat 内部事件。
    ///
    /// `timeout_ms`：0 = 不等待；-1 = 无限等待；>0 = 最多等待 ms。
    pub fn dispatch(&mut self, timeout_ms: i32) -> GuiResult<()> {
        self.seat
            .dispatch(timeout_ms)
            .map(|_| ())
            .map_err(|e| GuiError::SeatInit(format!("seat.dispatch 失败: {e}")))
    }

    /// 返回 libseat connection fd 的原始值（供 calloop Generic 注册）。
    ///
    /// 此 fd 可读时应调用 `dispatch(0)` 处理 seat 内部消息（如 session switch）。
    pub fn seat_raw_fd(&mut self) -> GuiResult<RawFd> {
        self.seat
            .get_fd()
            .map(|fd| fd.as_raw_fd())
            .map_err(|e| GuiError::SeatInit(format!("seat.get_fd 失败: {e}")))
    }

    /// 返回 libseat connection 的 BorrowedFd（供 calloop 注册）。
    pub fn seat_borrowed_fd(&mut self) -> GuiResult<BorrowedFd<'_>> {
        self.seat
            .get_fd()
            .map_err(|e| GuiError::SeatInit(format!("seat.get_fd 失败: {e}")))
    }
}

// GuiSession Drop：drop seat → libseat_close_seat → 归还所有设备权限（含 DRM master）
// 不需要显式 impl Drop，Seat 的 Drop 已处理。
