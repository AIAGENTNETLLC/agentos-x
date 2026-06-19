//! firstboot-shell-demo — 批次3 产品级首配交互验证（Linux-only）
//!
//! Phase: T-graphical WP-3（AgentXGuiShell compositor 集成·首配三步表单真可交互）
//!
//! 目标：用户用鼠标键盘真操作完成首配三步表单：
//!   Network（DHCP / Static / WiFi）→ LLM（Remote / Local / Skip）→ Identity（Register / Offline）→ Done
//!
//! 交互说明：
//!   - 鼠标点击 DHCP/Static/WiFi badge → 切换网络模式
//!   - 鼠标点击「下一步」按钮 → 推进步骤（验证通过才推进）
//!   - 鼠标点击「上一步」按钮 → 退回上一步骤
//!   - 鼠标点击输入字段 → 聚焦该字段（字段边框变深青）
//!   - 键盘输入字符 → 追加到聚焦字段文本
//!   - Backspace → 删除聚焦字段最后一个字符
//!   - Tab → 循环切换焦点到下一个字段
//!   - Enter → 触发「下一步」（与点击按钮等效）
//!   - Esc → 取消当前字段焦点
//!   - Step 3：点击「完成配置」= Enter / 点击「跳过」= 离线模式直达 Done
//!   - 首配 Done 后 2 秒自动退出
//!
//! 架构：
//!   AgentXGuiShell::new() 组装 GuiSession + DrmBackend + VelloRenderer + InputBackend
//!   run_loop() 启动 calloop 三 fd 事件循环（DRM/libinput/libseat）
//!   每帧：firstboot_layout() → build_firstboot_scene_with_layout() + 光标叠加 → queue_flip
//!   命中测试：layout.hit_test(cursor_x, cursor_y) → HitElement → FirstbootEvent → apply()
//!
//! 运行（宇 Linux，seatd 服务 + 真实显示器 + NVIDIA RTX3060）：
//!   cargo run --example firstboot-shell-demo -p agentx-interaction

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("firstboot-shell-demo is Linux-only");
    eprintln!("本机 macOS cargo check 验证结构正确，真实运行需宇 Linux build。");
}

#[cfg(target_os = "linux")]
fn main() {
    eprintln!("[firstboot-shell-demo] WP-3 首配交互验证 starting...");
    eprintln!("[firstboot-shell-demo] 目标：鼠标键盘完成三步首配表单·首配完成后 2s 退出");

    if let Err(e) = run() {
        eprintln!("[firstboot-shell-demo] FATAL: {}", e);
        std::process::exit(1);
    }

    eprintln!("[firstboot-shell-demo] Done. 首配完成，所有资源已归还。");
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use agentx_interaction::gui::shell::AgentXGuiShell;

    eprintln!("[firstboot-shell-demo] 初始化 AgentXGuiShell...");
    let shell = AgentXGuiShell::new()?;

    eprintln!("[firstboot-shell-demo] 启动首配交互循环...");
    shell.run_loop()?;

    Ok(())
}
