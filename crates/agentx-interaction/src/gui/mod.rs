//! AgentX 图形桌面层（T6 interaction/gui 子层）
//!
//! 仅在 Linux 上编译图形后端（DRM/KMS/Smithay/wgpu/vello）。
//! 跨平台公共类型（firstboot 数据模型、接口 trait）不受 cfg 门限制，
//! macOS `cargo check` 可直接通过。
//!
//! 三层数据流：
//!   [DRM/KMS 硬件]
//!     → [mechanism 子层: DrmBackend — smithay + libseat + libinput]
//!     → [渲染桥接子层: VelloRenderer — wgpu + vello + cosmic-text]
//!     → [shell 策略层: ShellState — 指针/窗口焦点/输入分发]
//!     → [firstboot 配置 app: FirstbootApp — 网络/LLM/身份激活三步表单]
//!
//! 依赖铁律（上阶段研究锁定）：
//!   compositor: smithay 0.7.0（features: backend_drm + backend_gbm +
//!               backend_libinput + backend_session_libseat + backend_udev +
//!               backend_vulkan + wayland_frontend + renderer_multi）
//!   GPU 渲染:   wgpu 29.0.3（feature: vulkan）+ vello 0.9.0（feature: wgpu）
//!   文字/矢量:  cosmic-text 0.19.0 + swash 0.2.7
//!   seat 管理:  libseat 0.2.4（smithay backend_session_libseat 内含）
//!   DRM/KMS:   drm 0.15.0 + gbm 0.18.0 + smithay-drm-extras 0.1.0
//!   桥接句柄:  raw-window-handle 0.6.2（含 DrmWindowHandle/GbmWindowHandle）
//!
//! 施工顺序（供 ai-agentx-engineer 审后决定）：
//!   T-graphical-0: DrmBackend 跑通（smithay DRM/KMS 初始化，宇 Linux 验）
//!   T-graphical-1: VelloRenderer 接通（GBM → wgpu Surface → vello Scene）
//!   T-graphical-2: ShellState 桌面 chrome（指针/顶栏/dock 占位）
//!   T-graphical-3: FirstbootApp 三步表单完整可交互

// ─── 跨平台公共类型（macOS cargo check 可见）──────────────────────────────

/// i18n 字符串表 + Locale（首版 zh-CN 主 + en 兜底·跨平台·零图形依赖）
pub mod i18n;

pub mod firstboot;

/// 对话主界面数据模型（firstboot 完成后的全屏对话·纯状态机·零图形依赖）
pub mod conversation;

/// 文本输入编辑层（光标/选区/鼠标命中/复制粘贴/快捷键·基于 cosmic-text Editor）
/// cosmic-text 是 linux-only dep，故本模块同样 linux-gated（宇上编译/测试）。
#[cfg(target_os = "linux")]
pub mod text_edit;

/// 安装引导数据模型（ISO live 启动后装机五步流程·纯状态机·零图形依赖）
pub mod installer;

/// 系统健康一屏数据模型（OS 内置 dashboard·纯数据 + /proc 解析·零图形依赖）
pub mod dashboard;

/// 多窗口 / 工作区数据模型（E-6·窗口集合 + z 序 + 浮动/平铺布局·纯几何·零图形依赖）
pub mod window;

/// 窗口合成器（compositor·按 z 序合成多窗口装饰 + 命中分发 + 标题栏拖动·依赖 vello/style/text·Linux-only）
#[cfg(target_os = "linux")]
pub mod compositor;

/// 剪贴板数据模型（E-1·wl-clipboard 语义 copy/paste 双选区·进程内缓冲·零图形依赖）
pub mod clipboard;

/// 右键上下文菜单（复制/剪切/粘贴/全选·全模式可用·vello 渲染→linux）
#[cfg(target_os = "linux")]
pub mod context_menu;

/// 桌面通知数据模型（E-2·libnotify 语义·通知队列 + 气泡堆叠布局·零图形依赖）
pub mod notification;

/// 显示器 / HiDPI / 多显示器 / 热插拔数据模型（E-3/E-4/E-5·connector + scale + 全局布局·零图形依赖）
pub mod display;

// 注：早期手搓的 in-process 拼音查表引擎 `ime` 已被 `rime`（嵌入 librime 成熟引擎）取代，
// 不再编译（源文件 ime.rs / pinyin_dict.tsv 暂留仓库·后续清理）。中文输入见 gui::rime。

// ─── Linux-only 图形后端（macOS skip）────────────────────────────────────

/// 中文输入法引擎：嵌入 librime（dlopen·成熟引擎·分词/联想/全套快捷键·优雅降级）。
#[cfg(target_os = "linux")]
pub mod rime;

#[cfg(target_os = "linux")]
pub mod session;

#[cfg(target_os = "linux")]
pub mod drm_backend;

#[cfg(target_os = "linux")]
pub mod input;

#[cfg(target_os = "linux")]
pub mod render;

#[cfg(target_os = "linux")]
pub mod shell;

/// 首配 UI 表单渲染（vello 场景·T-g1 WP-1A）
#[cfg(target_os = "linux")]
pub mod firstboot_ui;

/// 文字渲染（cosmic-text + vello·T-g1 WP-1B）
#[cfg(target_os = "linux")]
pub mod text;

/// 共享视觉样式层（Mac 系统级质感统一·软阴影/发丝线边框/毛玻璃/调色板·T7）
#[cfg(target_os = "linux")]
pub mod style;

/// 对话主界面渲染（vello 场景·Mac 全屏对话视觉）
#[cfg(target_os = "linux")]
pub mod conversation_ui;

/// 安装引导界面渲染（vello 场景·Mac 安装助理风格·五页）
#[cfg(target_os = "linux")]
pub mod installer_ui;

/// 系统健康一屏渲染（vello 场景·Mac 风一屏·资源卡/agent 卡/最近动作）
#[cfg(target_os = "linux")]
pub mod dashboard_ui;

// ─── 顶层接口 trait（依赖 soul 层类型，不暴露 DRM/wgpu 类型到模块外）──────

/// 图形桌面 shell 的生命周期接口。
///
/// 上层（product-agentx / apps/agentx-cli）通过此 trait 启停 GUI，
/// 不感知 DRM/wgpu/Smithay 实现细节。
// 注：不加 Send bound——compositor 单线程，DrmBackend 持 libseat/DRM fd 等非 Send 资源（图形栈常态）。
pub trait GuiShell {
    /// 启动 compositor + 渲染循环（阻塞，直到 shutdown）。
    /// 首次调用前必须完成 seat / DRM 设备初始化。
    fn start(&mut self) -> GuiResult<()>;

    /// 优雅停止：刷新最后一帧、释放 DRM master、关闭 libseat session。
    fn stop(&mut self) -> GuiResult<()>;

    /// 将一个 firstboot 配置事件注入 shell 状态机。
    /// 在 firstboot app 完成前，shell 将所有输入路由到 firstboot 流程。
    fn inject_firstboot_event(&mut self, event: firstboot::FirstbootEvent) -> GuiResult<()>;

    /// 查询 firstboot 流程是否已完成（用于 daemon 主循环判断是否继续启动）。
    fn firstboot_done(&self) -> bool;
}

/// GUI 操作统一错误类型（跨平台可见，不依赖 Linux-only 类型）。
#[derive(Debug)]
pub enum GuiError {
    /// DRM 设备初始化失败（Linux-only，含详细原因字符串）
    DrmInit(String),
    /// libseat session 建立失败
    SeatInit(String),
    /// wgpu 设备/Surface 创建失败
    RenderInit(String),
    /// 事件循环意外退出
    EventLoopExited,
    /// firstboot 流程验证失败（如网络配置格式错误）
    FirstbootValidation(String),
}

impl std::fmt::Display for GuiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GuiError::DrmInit(s) => write!(f, "DRM 初始化失败: {s}"),
            GuiError::SeatInit(s) => write!(f, "seat 建立失败: {s}"),
            GuiError::RenderInit(s) => write!(f, "渲染器初始化失败: {s}"),
            GuiError::EventLoopExited => write!(f, "事件循环意外退出"),
            GuiError::FirstbootValidation(s) => write!(f, "firstboot 验证失败: {s}"),
        }
    }
}

impl std::error::Error for GuiError {}

/// GUI 操作统一 Result 类型别名。
pub type GuiResult<T> = Result<T, GuiError>;
