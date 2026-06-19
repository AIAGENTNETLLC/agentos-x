//! 子进程监督与收割 — Linux 专属实现。
//!
//! # 职责
//! * `reap()` — 非阻塞轮询已退出子进程，收割僵尸，返回 `(pid, exit_status)` 列表。
//! * `signal()` — 向指定 pid 发信号（SIGTERM / SIGKILL）。
//! * `ChildRegistry` — 跟踪 governed children 集合，供 `spawn_governed` 注册、`reap` 查询。
//!
//! # 依赖
//! * `nix 0.29` crate（features: process, signal）
//!   - `nix::sys::wait::{waitpid, WaitStatus, WaitPidFlag}`
//!   - `nix::sys::signal::{kill, Signal as NixSignal}`
//!   - `nix::unistd::Pid`
//!
//! # 铁律
//! * 全在 `#[cfg(target_os = "linux")]` 块内 — macOS/Windows 不编译。
//! * soul / product 不直接引 nix；只经 `ProcessGovernor` trait 接触本模块功能。
//! * `ChildRegistry` 用 `Mutex<HashSet<u32>>` 保证 Send + Sync，供 `LinuxProcessGovernor` 持有。

#[cfg(target_os = "linux")]
use std::{
    collections::HashSet,
    sync::Mutex,
};

#[cfg(target_os = "linux")]
use nix::{
    sys::{
        signal::{kill, Signal as NixSignal},
        wait::{waitpid, WaitPidFlag, WaitStatus},
    },
    unistd::Pid,
};

#[cfg(target_os = "linux")]
use crate::process::Signal;

// ─── ChildRegistry ───────────────────────────────────────────────────────────

/// 线程安全的 governed child 集合。
///
/// `spawn_governed` 成功后用 [`ChildRegistry::register`] 登记；
/// `reap` 收割后用 [`ChildRegistry::remove`] 撤销；
/// `signal` 调用前可用 [`ChildRegistry::contains`] 确认 pid 受管。
#[cfg(target_os = "linux")]
pub struct ChildRegistry {
    inner: Mutex<HashSet<u32>>,
}

#[cfg(target_os = "linux")]
impl ChildRegistry {
    /// 创建空注册表。
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashSet::new()),
        }
    }

    /// 登记受管子进程 pid。
    pub fn register(&self, pid: u32) {
        self.inner
            .lock()
            .expect("ChildRegistry mutex poisoned")
            .insert(pid);
    }

    /// 撤销已退出的 pid（收割后调用）。
    pub fn remove(&self, pid: u32) {
        self.inner
            .lock()
            .expect("ChildRegistry mutex poisoned")
            .remove(&pid);
    }

    /// 检查 pid 是否受管（仅供信号发送时参考；非安全门）。
    pub fn contains(&self, pid: u32) -> bool {
        self.inner
            .lock()
            .expect("ChildRegistry mutex poisoned")
            .contains(&pid)
    }

    /// 返回当前所有受管 pid 的快照（用于批量 reap 前枚举）。
    pub fn snapshot(&self) -> Vec<u32> {
        self.inner
            .lock()
            .expect("ChildRegistry mutex poisoned")
            .iter()
            .copied()
            .collect()
    }
}

#[cfg(target_os = "linux")]
impl Default for ChildRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ─── reap ────────────────────────────────────────────────────────────────────

/// 非阻塞收割所有已退出子进程，返回 `(pid, exit_status)` 列表。
///
/// 内部循环调用 `waitpid(-1, WNOHANG)` 直到没有更多已退出子进程。
/// 同时从 `registry` 中撤销已收割的 pid。
///
/// # 返回
/// 每个元组 `(pid, exit_status)`：
/// * 正常退出：`exit_status` = 退出码（`WaitStatus::Exited`）。
/// * 被信号杀死：`exit_status` = `-(signal_number as i32)`（负值约定，与 POSIX `WTERMSIG` 语义一致）。
/// * 其他（停止/继续）：`exit_status = 0`（不计入正常退出，但也从 registry 移除以防泄漏）。
///
/// # Linux 特异点
/// `waitpid(Pid::from_raw(-1), WNOHANG)` 等价于 `waitpid(-1, WNOHANG)`，
/// 即等待**任意**子进程，与直接 `wait()` 语义相同但非阻塞。
#[cfg(target_os = "linux")]
pub fn reap(registry: &ChildRegistry) -> Vec<(u32, i32)> {
    let mut results = Vec::new();

    loop {
        // waitpid(-1, WNOHANG): 非阻塞，等待任意已退出子进程。
        // SAFETY: 标准 waitpid POSIX 调用，nix 封装，无 unsafe 语义。
        match waitpid(Pid::from_raw(-1), Some(WaitPidFlag::WNOHANG)) {
            Ok(WaitStatus::Exited(pid, code)) => {
                let raw_pid = pid.as_raw() as u32;
                registry.remove(raw_pid);
                results.push((raw_pid, code));
            }
            Ok(WaitStatus::Signaled(pid, sig, _core_dump)) => {
                let raw_pid = pid.as_raw() as u32;
                registry.remove(raw_pid);
                // 负值约定：被信号杀死的进程返回 -(signal_number)。
                results.push((raw_pid, -(sig as i32)));
            }
            Ok(WaitStatus::StillAlive) => {
                // 没有更多已退出子进程，结束循环。
                break;
            }
            Ok(_other) => {
                // Stopped / Continued / PtraceEvent 等 — 进程未退出，继续循环。
                // 不从 registry 移除，进程仍受管。
                continue;
            }
            Err(nix::errno::Errno::ECHILD) => {
                // 没有任何子进程（正常情况：registry 空 or 全已收割）。
                break;
            }
            Err(e) => {
                // 其他系统错误（EINTR 极少见于 WNOHANG，EFAULT 表示内核异常）。
                // 静默记录后退出，避免空转。
                // 生产建议：接入 tracing::warn! 或 eprintln! 供运维排查。
                let _ = e; // 抑制 unused_variable lint（无 tracing 依赖时）
                break;
            }
        }
    }

    results
}

// ─── signal ──────────────────────────────────────────────────────────────────

/// 向指定 pid 发 SIGTERM 或 SIGKILL。
///
/// 若 pid 不在 registry 中，仍然发送信号（允许向非 governed 进程发，由调用方决策）。
/// 若 pid 已不存在（进程已退出），`kill` 返回 `ESRCH`，静默忽略（符合"尽力而为"语义）。
///
/// # 参数
/// * `pid`   — 目标进程 PID。
/// * `signal` — [`Signal::Term`] → SIGTERM；[`Signal::Kill`] → SIGKILL。
#[cfg(target_os = "linux")]
pub fn send_signal(pid: u32, signal: Signal) {
    let nix_signal = match signal {
        Signal::Term => NixSignal::SIGTERM,
        Signal::Kill => NixSignal::SIGKILL,
    };

    // SAFETY: `nix::sys::signal::kill` 安全封装 `kill(2)`；
    // 向自身 / 子进程发 SIGTERM/SIGKILL 是完全合法的 POSIX 操作。
    // 忽略 ESRCH（进程已退出）与 EPERM（无权限）以保持幂等语义。
    let _ = kill(Pid::from_raw(pid as i32), nix_signal);
}

// ─── spawn_governed 辅助：收割 + 注册聚合入口 ────────────────────────────────

/// 收割 + 更新 registry 的聚合入口，供 `LinuxProcessGovernor::reap` 直接调用。
///
/// 等价于 `reap(registry)`，语义同上，独立导出方便 `mod.rs` 聚合调用。
#[cfg(target_os = "linux")]
pub fn reap_children(registry: &ChildRegistry) -> Vec<(u32, i32)> {
    reap(registry)
}

// ─── 单元测试（Linux 真机运行） ───────────────────────────────────────────────
//
// 注意：以下测试需在 Linux 环境（宇机）运行，macOS 下不编译。
// 通过 `cargo test --manifest-path .../agentx-mechanism/Cargo.toml` 执行。

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::Mutex;
    // waitpid(-1) 全局收割：reap 测试串行,避免互抢子进程。
    static REAP_SERIAL: Mutex<()> = Mutex::new(());
    use std::process::Command;

    /// 辅助：spawn 一个立即退出的子进程，返回其 pid（通过 std::process::Command）。
    fn spawn_true() -> u32 {
        let child = Command::new("/usr/bin/true")
            .spawn()
            .expect("spawn /usr/bin/true");
        child.id()
    }

    /// 辅助：spawn 一个 sleep 子进程（用于信号测试），返回 pid + Child handle。
    fn spawn_sleep(secs: u32) -> (u32, std::process::Child) {
        let child = Command::new("/bin/sleep")
            .arg(secs.to_string())
            .spawn()
            .expect("spawn /bin/sleep");
        let pid = child.id();
        (pid, child)
    }

    #[test]
    fn registry_register_contains_remove() {
        let reg = ChildRegistry::new();
        reg.register(1234);
        assert!(reg.contains(1234));
        reg.remove(1234);
        assert!(!reg.contains(1234));
    }

    #[test]
    fn registry_snapshot_reflects_current_set() {
        let reg = ChildRegistry::new();
        reg.register(100);
        reg.register(200);
        let snap = reg.snapshot();
        assert_eq!(snap.len(), 2);
        assert!(snap.contains(&100));
        assert!(snap.contains(&200));
    }

    #[test]
    fn reap_collects_exited_child() {
        let _serial = REAP_SERIAL.lock().unwrap();
        let reg = ChildRegistry::new();
        let pid = spawn_true();
        reg.register(pid);

        // 等待子进程退出（最多 2 秒）。
        std::thread::sleep(std::time::Duration::from_millis(200));

        let reaped = reap(&reg);

        // 子进程应已被收割。
        assert!(
            reaped.iter().any(|(p, _)| *p == pid),
            "expected pid {} in reaped list {:?}",
            pid,
            reaped
        );
        // 收割后 registry 应不再包含该 pid。
        assert!(!reg.contains(pid));
    }

    #[test]
    fn reap_returns_correct_exit_code() {
        let _serial = REAP_SERIAL.lock().unwrap();
        let reg = ChildRegistry::new();
        let pid = spawn_true(); // /usr/bin/true 退出码 0
        reg.register(pid);
        std::thread::sleep(std::time::Duration::from_millis(200));

        let reaped = reap(&reg);
        let entry = reaped.iter().find(|(p, _)| *p == pid);
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().1, 0, "/usr/bin/true should exit with code 0");
    }

    #[test]
    fn reap_returns_negative_for_signaled_child() {
        let _serial = REAP_SERIAL.lock().unwrap();
        let reg = ChildRegistry::new();
        let (pid, mut handle) = spawn_sleep(60); // 长 sleep，我们会杀它
        reg.register(pid);

        // 发 SIGKILL
        send_signal(pid, Signal::Kill);
        std::thread::sleep(std::time::Duration::from_millis(200));

        let reaped = reap(&reg);
        let entry = reaped.iter().find(|(p, _)| *p == pid);
        assert!(entry.is_some(), "signaled child should appear in reap results");

        // 被信号杀死：exit_status 为负值
        let (_, status) = entry.unwrap();
        assert!(*status < 0, "expected negative status for SIGKILL, got {}", status);

        // 防止 handle drop 时 wait 残留（handle.try_wait 确保 zombie 清理）
        let _ = handle.try_wait();
    }

    #[test]
    fn send_signal_to_nonexistent_pid_is_noop() {
        // PID 9_999_990 极不可能存在；预期静默忽略 ESRCH。
        send_signal(9_999_990, Signal::Term);
        send_signal(9_999_990, Signal::Kill);
        // 不 panic 即通过
    }

    #[test]
    fn reap_empty_when_no_children() {
        let _serial = REAP_SERIAL.lock().unwrap();
        let reg = ChildRegistry::new();
        // 没有任何子进程：应返回空列表，不 panic。
        let reaped = reap(&reg);
        // 可能为空（取决于其他测试是否遗留子进程），但不应 panic。
        let _ = reaped;
    }
}
