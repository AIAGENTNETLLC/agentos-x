//! AgentX 交互接入层：人/agent 对话入口。禁跨过 soul 直连 mechanism。
//!
//! 子模块：
//! - `nl_entry`：自然语言请求 → agent 推理/规划 → 机器操作分派（跨平台）
//! - `gui`：图形桌面 shell（T6 interaction/gui 子层）
//!   - `gui::firstboot`：首配 UI 数据模型 + 本地校验（跨平台·零网络零LLM依赖）
//!   - `gui::drm_backend`：DRM/KMS + libseat + libinput（Linux-only）
//!   - `gui::render`：wgpu + vello + cosmic-text 渲染器（Linux-only）
//!   - `gui::shell`：AgentXGuiShell 主循环（Linux-only）

pub mod nl_entry;
pub use nl_entry::{NlEntry, NlOutcome, NlPlanner, NlRequest, OperationDispatcher, PlannedOp};

/// 图形桌面 shell（T6 interaction/gui 子层）
///
/// 跨平台公共类型（firstboot 数据模型·GuiShell trait）在所有平台可见。
/// Linux-only 后端（DRM/wgpu/vello）由各子模块内部 cfg(target_os="linux") 门控。
pub mod gui;
