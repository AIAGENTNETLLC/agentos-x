//! libinput 输入后端（Linux-only · input 0.9 · 批次2C）
//!
//! InputBackend 通过 libinput udev 后端扫描 seat0 上的所有输入设备，
//! 经共享 GuiSession 的 open_device 获取设备 fd（libseat 权限通道），
//! 将底层 libinput 事件转换为本模块定义的 InputEvent 枚举。
//!
//! 关键设计：
//!   - LibinputInterface 实现（SeatInterface）保存 *mut GuiSession 裸指针；
//!     Libinput 生命周期严格短于 GuiSession（由调用方 example 保证），
//!     所有调用都发生在同一线程（图形栈单线程）。
//!   - open_restricted 经 session.open_device() 打开设备，将 Device 保存在
//!     SeatInterface.open_devices 中（按 fd 索引），fd 传给 libinput。
//!   - close_restricted 按 fd 从 open_devices 取出 Device 并通过 session.close_device()
//!     归还，从而维护 libseat 设备计数。
//!   - InputBackend::dispatch() 调用 libinput.dispatch()，然后 drain 迭代器收集事件。
//!   - as_raw_fd() 暴露 libinput fd 供 calloop Generic 注册。
//!
//! 底层事件枚举 InputEvent 只携带原始数值，语义映射（按钮→UI 动作）留批次3。
//!
//! 整文件位于 #[cfg(target_os = "linux")] 门控模块内。

use std::collections::HashMap;
use std::os::unix::io::{AsFd, AsRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::fd::FromRawFd;
use std::path::Path;

use input::{Libinput, LibinputInterface};
use input::event::keyboard::KeyboardEventTrait;
use input::event::pointer::PointerEventTrait;

use super::{GuiError, GuiResult};
use super::session::GuiSession;

// ─── 底层输入事件枚举 ─────────────────────────────────────────────────────────

/// 底层输入事件（libinput → InputEvent）。
///
/// 不携带语义（NextStep / TabFocus 等 FirstbootEvent）——语义映射留批次3。
#[derive(Debug, Clone)]
pub enum InputEvent {
    /// 鼠标/触控板相对移动（单位：像素/libinput 单位）
    PointerMotion { dx: f64, dy: f64 },
    /// 绝对坐标指针移动（屏幕像素坐标·VNC/usb-tablet 设备产生）。
    ///
    /// x/y 已通过 absolute_x_transformed / absolute_y_transformed 转换为屏幕像素。
    /// shell 收到此事件后应将光标位置直接设置为 (x, y)，不做累加。
    PointerMotionAbsolute { x: f64, y: f64 },
    /// 鼠标按键（BTN_LEFT=272 / BTN_RIGHT=273 / BTN_MIDDLE=274）
    PointerButton { button: u32, pressed: bool },
    /// 键盘按键（Linux keycode，如 KEY_ESC=1 / KEY_ENTER=28）
    Keyboard { key: u32, pressed: bool },
}

// ─── LibinputInterface 实现（经 libseat 权限通道）──────────────────────────────

/// LibinputInterface 实现：将 libinput 的设备打开/关闭请求路由到 GuiSession。
///
/// # 生命周期安全约定
/// `session_ptr` 裸指针由调用方（InputBackend::new）传入，指向 GuiSession。
/// 调用方必须确保 GuiSession 的生命周期严格长于持有此 SeatInterface 的 Libinput 实例。
/// 图形事件循环是单线程的，不存在跨线程并发问题。
struct SeatInterface {
    /// GuiSession 裸指针（不持有所有权，由调用方保证生命周期）
    session_ptr: *mut GuiSession,
    /// 已打开设备表（RawFd → libseat::Device），close_restricted 时按 fd 归还
    open_devices: HashMap<RawFd, libseat::Device>,
}

// SeatInterface 只在单线程图形循环中使用；裸指针未跨线程，明确 !Send/!Sync。
// （Libinput 本身也不是 Send，所以图形栈已是单线程约定。）

impl LibinputInterface for SeatInterface {
    /// libinput 请求打开设备 `path`（如 /dev/input/event0）。
    ///
    /// 经 GuiSession::open_device 获取 libseat 权限，返回 OwnedFd 给 libinput。
    fn open_restricted(&mut self, path: &Path, _flags: i32) -> Result<OwnedFd, i32> {
        // SAFETY: session_ptr 由调用方保证有效（见结构体注释）
        let session = unsafe { &mut *self.session_ptr };
        match session.open_device(path) {
            Ok(device) => {
                let raw_fd = device.as_fd().as_raw_fd();
                // 复制 fd 传给 libinput（libinput 持有一份，我们保留 Device 保活 libseat 端）
                let dup_fd = unsafe {
                    let raw = libc::dup(raw_fd);
                    if raw < 0 {
                        // dup 失败，归还 device
                        let _ = session.close_device(device);
                        return Err(std::io::Error::last_os_error()
                            .raw_os_error()
                            .unwrap_or(libc::EIO));
                    }
                    OwnedFd::from_raw_fd(raw)
                };
                // 记录 device，key = dup_fd 的 raw（即 libinput 持有的 fd）
                let dup_raw = dup_fd.as_raw_fd();
                self.open_devices.insert(dup_raw, device);
                Ok(dup_fd)
            }
            Err(e) => {
                // session.open_device 失败（设备无权限 / 不存在）
                eprintln!("[input] open_restricted({:?}) 失败: {e}", path);
                Err(libc::EACCES)
            }
        }
    }

    /// libinput 请求关闭设备 fd（对应 open_restricted 返回的 OwnedFd）。
    fn close_restricted(&mut self, fd: OwnedFd) {
        let raw = fd.as_raw_fd();
        // SAFETY: session_ptr 由调用方保证有效
        let session = unsafe { &mut *self.session_ptr };
        if let Some(device) = self.open_devices.remove(&raw) {
            let _ = session.close_device(device);
        }
        // fd (OwnedFd) 在此 drop，关闭 dup 出的 fd
    }
}

// ─── InputBackend ─────────────────────────────────────────────────────────────

/// libinput 输入后端。
///
/// 持有 Libinput 上下文（udev 后端，绑定 seat0），对外暴露：
/// - `new(session, screen_width, screen_height)` — 构造，经 GuiSession 初始化 libinput udev 上下文
/// - `set_screen_size(w, h)` — 运行时更新屏幕分辨率（分辨率变化时调用）
/// - `dispatch()`            — 读取并返回当前可用的 InputEvent 列表
/// - `as_raw_fd()`           — libinput fd（供 calloop Generic 注册）
pub struct InputBackend {
    libinput: Libinput,
    /// 屏幕宽度（像素），用于绝对坐标指针事件的坐标转换
    screen_width: u32,
    /// 屏幕高度（像素），用于绝对坐标指针事件的坐标转换
    screen_height: u32,
}

impl InputBackend {
    /// 构造 InputBackend。
    ///
    /// `session` 必须保持存活，直到 InputBackend 被 drop。
    /// `screen_width` / `screen_height` 为当前输出分辨率（像素），
    /// 用于将绝对坐标设备的归一化坐标映射到屏幕像素。
    /// 分辨率变化时调用 `set_screen_size` 同步更新。
    ///
    /// 内部创建 SeatInterface（保存 session 裸指针），
    /// 用 Libinput::new_with_udev + udev_assign_seat("seat0") 初始化。
    pub fn new(session: &mut GuiSession, screen_width: u32, screen_height: u32) -> GuiResult<Self> {
        let interface = SeatInterface {
            session_ptr: session as *mut GuiSession,
            open_devices: HashMap::new(),
        };

        let mut libinput = Libinput::new_with_udev(interface);
        libinput
            .udev_assign_seat("seat0")
            .map_err(|_| GuiError::SeatInit("libinput udev_assign_seat(seat0) 失败".into()))?;

        Ok(Self { libinput, screen_width, screen_height })
    }

    /// 更新屏幕分辨率（输出尺寸变化时同步调用）。
    ///
    /// 后续 dispatch() 产生的 PointerMotionAbsolute 事件坐标将使用新分辨率转换。
    pub fn set_screen_size(&mut self, width: u32, height: u32) {
        self.screen_width = width;
        self.screen_height = height;
    }

    /// 分发 libinput 事件，返回本轮所有底层 InputEvent。
    ///
    /// 内部调用 libinput.dispatch()（读取内核事件队列），
    /// 然后通过 Iterator 收集并转换事件。
    ///
    /// 转换规则：
    ///   - Event::Pointer(Motion(e))         → InputEvent::PointerMotion { dx, dy }（相对位移）
    ///   - Event::Pointer(MotionAbsolute(e))  → InputEvent::PointerMotionAbsolute { x, y }（绝对像素坐标）
    ///   - Event::Pointer(Button(e))          → InputEvent::PointerButton { button, pressed }
    ///   - Event::Keyboard(Key(e))            → InputEvent::Keyboard { key, pressed }
    ///   - Device 添加/移除事件静默跳过（仅打印 debug 信息）
    ///   - 其他事件忽略
    pub fn dispatch(&mut self) -> Vec<InputEvent> {
        use input::event::Event;
        use input::event::keyboard::KeyboardEvent;
        use input::event::pointer::PointerEvent;
        use input::event::keyboard::KeyState;
        use input::event::pointer::ButtonState;

        if let Err(e) = self.libinput.dispatch() {
            eprintln!("[input] libinput.dispatch() 失败: {e}");
            return Vec::new();
        }

        // 快照当前屏幕尺寸（避免在循环中借用 self）
        let sw = self.screen_width;
        let sh = self.screen_height;

        let mut events = Vec::new();
        // Libinput 实现了 Iterator<Item = Event>，drain 当前队列
        for ev in &mut self.libinput {
            match ev {
                Event::Pointer(PointerEvent::Motion(m)) => {
                    // 相对位移（真实鼠标 / 触控板）
                    events.push(InputEvent::PointerMotion {
                        dx: m.dx(),
                        dy: m.dy(),
                    });
                }
                Event::Pointer(PointerEvent::MotionAbsolute(m)) => {
                    // 绝对坐标（VNC / usb-tablet），转换为屏幕像素后发出。
                    // absolute_x_transformed / absolute_y_transformed 将设备归一化坐标
                    // 映射到 [0, width) / [0, height) 的像素范围。
                    let x = m.absolute_x_transformed(sw);
                    let y = m.absolute_y_transformed(sh);
                    events.push(InputEvent::PointerMotionAbsolute { x, y });
                }
                Event::Pointer(PointerEvent::Button(b)) => {
                    let pressed = matches!(b.button_state(), ButtonState::Pressed);
                    events.push(InputEvent::PointerButton {
                        button: b.button(),
                        pressed,
                    });
                }
                Event::Keyboard(KeyboardEvent::Key(k)) => {
                    let pressed = matches!(k.key_state(), KeyState::Pressed);
                    events.push(InputEvent::Keyboard {
                        key: k.key(),
                        pressed,
                    });
                }
                Event::Device(_dev_ev) => {
                    // 设备添加/移除，仅记录
                    eprintln!("[input] 设备事件（添加/移除）");
                }
                _ => {
                    // 触摸/手势/平板等，批次2C 暂不处理
                }
            }
        }
        events
    }

    /// 返回 libinput fd 原始值（供 calloop Generic 注册）。
    pub fn as_raw_fd(&self) -> RawFd {
        self.libinput.as_raw_fd()
    }
}
