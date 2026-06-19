//! T4 PID1 init 机制 — Linux 专属（cfg linux）。
//!
//! AgentX 作为 init（PID1）运行时的两项 init 特权职责：
//! 1. 收割**所有**孤儿子进程（PID1 会继承全机孤儿，必须 reap 否则僵尸堆积）。
//! 2. init 信号处理：SIGTERM/SIGINT → 优雅关停标志（主循环轮询）。
//!
//! **本机(macOS)编不了本 cfg(linux) 模块；真编译 + 真跑（容器/VM 内当 PID1）必须宇(Linux)。**
//! 编排策略（boot 序、服务监督、关停）在 `agentx_soul::init_runner`（portable）。

#![cfg(target_os = "linux")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// 优雅关停请求标志（Arc 包装·signal-hook flag::register 需 `Arc<AtomicBool>`）。
/// 惰性初始化，全进程共享一个 flag。
static SHUTDOWN_FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();

fn shutdown_flag() -> &'static Arc<AtomicBool> {
    SHUTDOWN_FLAG.get_or_init(|| Arc::new(AtomicBool::new(false)))
}

/// PID1 特权：收割**所有**已退出的孤儿子进程（不只 tracked）。
/// `waitpid(-1, WNOHANG)` 循环直到无可收割。返回 (pid, 退出码) 列表。
/// 信号致死的进程退出码记为 `128 + signo`（shell 惯例）。
pub fn reap_all_orphans() -> Vec<(u32, i32)> {
    use nix::sys::wait::{waitpid, WaitPidFlag, WaitStatus};
    use nix::unistd::Pid;

    let mut reaped = Vec::new();
    loop {
        match waitpid(Pid::from_raw(-1), Some(WaitPidFlag::WNOHANG)) {
            Ok(WaitStatus::Exited(pid, status)) => {
                reaped.push((pid.as_raw() as u32, status));
            }
            Ok(WaitStatus::Signaled(pid, sig, _)) => {
                reaped.push((pid.as_raw() as u32, 128 + sig as i32));
            }
            // StillAlive = 暂无可收割；Err（如 ECHILD = 无子进程）= 收割完毕。
            Ok(WaitStatus::StillAlive) | Err(_) => break,
            // Stopped/Continued/PtraceEvent 等非终止状态：跳过继续收割。
            Ok(_) => continue,
        }
    }
    reaped
}

/// 装 init 信号处理器：SIGTERM/SIGINT → 置位 [`SHUTDOWN_REQUESTED`]（优雅关停）。
/// 用 signal-hook 的 flag 注册（async-signal-safe，只做原子置位，不在 handler 里跑业务）。
pub fn install_init_signal_handlers() -> Result<(), crate::process_governance::GovernanceError> {
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::flag;

    for sig in [SIGTERM, SIGINT] {
        flag::register(sig, Arc::clone(shutdown_flag())).map_err(|e| {
            crate::process_governance::GovernanceError::Failed(format!(
                "install init signal handler for {sig}: {e}"
            ))
        })?;
    }
    Ok(())
}

/// 主循环是否应优雅关停（轮询关停 flag）。
pub fn shutdown_requested() -> bool {
    shutdown_flag().load(Ordering::Relaxed)
}
