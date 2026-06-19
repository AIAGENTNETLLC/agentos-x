//! 进程治理模块 — mechanism 层唯一准碰 cgroup / namespace / seccomp 的统一入口。
//!
//! # 铁律
//! * 全实现在 mechanism crate；soul / product 不直接引 libc / nix / seccomp。
//! * Linux 真实现用 `#[cfg(target_os = "linux")]`；非 Linux 给可编译桩，返回
//!   [`GovernanceError::Unsupported`] 或 no-op。
//! * 本机（macOS）只 `cargo check` 可移植层（trait / specs / 桩）；Linux 实现在宇机真测。

use crate::process::{Signal, SpawnSpec};

// ─── 子模块声明（Linux 实现·B 阶段填入；先空占位，保证可编译） ───────────────────
#[cfg(target_os = "linux")]
pub mod cgroups; // TODO T1

#[cfg(target_os = "linux")]
pub mod namespaces; // TODO T1

#[cfg(target_os = "linux")]
pub mod seccomp; // TODO T1

#[cfg(target_os = "linux")]
pub mod supervision; // TODO T1

// ─── 公共类型 ────────────────────────────────────────────────────────────────────

/// cgroup v2 资源配额。`None` 表示该限制不启用。
#[derive(Debug, Clone, Default)]
pub struct CgroupLimits {
    /// CPU 用量上限（百分比，0–100*ncpu）。
    pub cpu_max_percent: Option<u32>,
    /// 内存上限（字节）。
    pub mem_max_bytes: Option<u64>,
    /// 最大子进程数（pids.max）。
    pub pids_max: Option<u32>,
    /// I/O 权重（blkio，范围 1–10000）。
    pub io_weight: Option<u16>,
}

/// 进程沙箱命名空间隔离规格。
#[derive(Debug, Clone, Default)]
pub struct SandboxSpec {
    pub pid_ns: bool,
    pub mount_ns: bool,
    pub net_ns: bool,
    pub uts_ns: bool,
    pub ipc_ns: bool,
}

/// seccomp 过滤规格。`default_deny = true` 表示默认拒绝，仅放行 `allow_syscalls` 中的系统调用。
#[derive(Debug, Clone, Default)]
pub struct SeccompProfile {
    pub default_deny: bool,
    pub allow_syscalls: Vec<String>,
}

/// 治理化 spawn 规格：在 [`SpawnSpec`] 基础上叠加 cgroup / namespace / seccomp。
#[derive(Debug, Clone, Default)]
pub struct GovernedSpawnSpec {
    /// 基础进程 spawn 规格（程序路径、参数、环境变量等）。
    pub base: SpawnSpec,
    /// cgroup 资源限制；`None` 表示不启用 cgroup 控制。
    pub limits: Option<CgroupLimits>,
    /// 命名空间沙箱；`None` 表示不做命名空间隔离。
    pub sandbox: Option<SandboxSpec>,
    /// seccomp 过滤；`None` 表示不加 seccomp 过滤器。
    pub seccomp: Option<SeccompProfile>,
}

/// 治理化子进程句柄（目前只暴露 pid；后续可扩展 cgroup 路径等）。
#[derive(Debug, Clone)]
pub struct GovernedChild {
    pub pid: u32,
}

/// 治理操作错误。
#[derive(Debug, thiserror::Error)]
pub enum GovernanceError {
    #[error("governance error: {0}")]
    Failed(String),
    #[error("unsupported on this platform")]
    Unsupported,
}

// ─── 核心 trait ──────────────────────────────────────────────────────────────────

/// 进程治理窄口 trait。
///
/// soul / product 通过此 trait 申请受控子进程，不直接调用 cgroup / namespace / seccomp API。
/// 所有实现必须 `Send + Sync`，以支持 tokio 多线程运行时。
pub trait ProcessGovernor: Send + Sync {
    /// 按 [`GovernedSpawnSpec`] spawn 一个受治理的子进程。
    ///
    /// Linux：应用 cgroup 限制、命名空间隔离、seccomp 过滤后 spawn。
    /// 非 Linux：返回 [`GovernanceError::Unsupported`]。
    fn spawn_governed(&self, spec: GovernedSpawnSpec) -> Result<GovernedChild, GovernanceError>;

    /// 收割已退出的子进程，返回 `(pid, exit_status)` 列表。
    ///
    /// 实现应非阻塞（`WNOHANG`），只返回已退出的，不等待仍在运行的子进程。
    fn reap(&self) -> Vec<(u32, i32)>;

    /// 向子进程发信号（SIGTERM / SIGKILL）。
    ///
    /// 非 Linux 桩实现为 no-op。
    fn signal(&self, pid: u32, signal: Signal);
}

// ─── 可移植桩实现（任何平台可编译） ─────────────────────────────────────────────

/// 可移植桩 `ProcessGovernor`。
///
/// 所有方法返回 [`GovernanceError::Unsupported`] 或 no-op，用于：
/// * macOS 开发时编译验证；
/// * 测试 harness mock；
/// * 非 Linux 平台占位。
pub struct StubProcessGovernor;

impl StubProcessGovernor {
    pub fn new() -> Self {
        Self
    }
}

impl Default for StubProcessGovernor {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessGovernor for StubProcessGovernor {
    fn spawn_governed(&self, _spec: GovernedSpawnSpec) -> Result<GovernedChild, GovernanceError> {
        Err(GovernanceError::Unsupported)
    }

    fn reap(&self) -> Vec<(u32, i32)> {
        vec![]
    }

    fn signal(&self, _pid: u32, _signal: Signal) {
        // no-op on non-Linux
    }
}

// ─── Linux 聚合实现声明（B 阶段填入；先桩接 TODO） ────────────────────────────────

/// Linux 下聚合 cgroup / namespace / seccomp / supervision 四组件的 `ProcessGovernor` 实现。
///
/// spawn_governed 流程：装 namespace pre_exec → spawn → 把 pid 加入 cgroup 限额 → 登记监督。
/// seccomp 过滤当前为 TODO（profile 存在时记录待补，见 seccomp.rs）。
/// **本机(macOS)编不了本 cfg(linux) 块，整合签名按各组件公开函数对齐；真编译+真测在宇(Linux)。**
#[cfg(target_os = "linux")]
pub struct LinuxProcessGovernor {
    registry: supervision::ChildRegistry,
}

#[cfg(target_os = "linux")]
impl LinuxProcessGovernor {
    pub fn new() -> Self {
        Self {
            registry: supervision::ChildRegistry::new(),
        }
    }
}

#[cfg(target_os = "linux")]
impl Default for LinuxProcessGovernor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "linux")]
impl ProcessGovernor for LinuxProcessGovernor {
    fn spawn_governed(&self, spec: GovernedSpawnSpec) -> Result<GovernedChild, GovernanceError> {
        use std::process::Command;
        let program = match spec.base.program {
            Some(p) => p,
            None => std::env::current_exe().map_err(|e| GovernanceError::Failed(e.to_string()))?,
        };
        let mut cmd = Command::new(program);
        cmd.args(&spec.base.args);
        for (k, v) in &spec.base.envs {
            cmd.env(k, v);
        }
        if let Some(cwd) = &spec.base.cwd {
            cmd.current_dir(cwd);
        }
        // namespace 隔离：在子进程 exec 前 unshare（pre_exec hook 内·async-signal-safe）。
        if let Some(sandbox) = &spec.sandbox {
            namespaces::attach_namespace_sandbox(&mut cmd, sandbox)?;
        }
        // seccomp：在 unshare 之后、exec 之前装 BPF 过滤器（pre_exec hook·只影响子进程线程）。
        // pre_exec 按注册顺序执行：先上面的 namespace unshare，再这里的 seccomp install。
        if let Some(profile) = spec.seccomp.clone() {
            use std::os::unix::process::CommandExt;
            // SAFETY: install_seccomp 只调 prctl/seccomp 系统调用（async-signal-safe）；
            // 子进程 fork 后单线程上下文，不触碰父进程分配器/锁。
            unsafe {
                cmd.pre_exec(move || {
                    seccomp::install_seccomp(&profile)
                        .map_err(|e| std::io::Error::other(e.to_string()))
                });
            }
        }
        let child = cmd.spawn().map_err(|e| GovernanceError::Failed(e.to_string()))?;
        let pid = child.id();
        // cgroup 限额：spawn 后把 pid 加入新建 cgroup（短暂窗口未限·v1 可接受）。
        if let Some(limits) = &spec.limits {
            cgroups::apply_cgroup_limits(pid, limits)?;
        }
        self.registry.register(pid);
        // detach：监督经 registry + reap，不持 Child handle。
        std::mem::forget(child);
        Ok(GovernedChild { pid })
    }

    fn reap(&self) -> Vec<(u32, i32)> {
        supervision::reap(&self.registry)
    }

    fn signal(&self, pid: u32, signal: Signal) {
        supervision::send_signal(pid, signal);
    }
}

// ─── 单元测试（纯可移植层，任何平台可运行） ──────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_spawn_returns_unsupported() {
        let g = StubProcessGovernor::new();
        let spec = GovernedSpawnSpec::default();
        assert!(matches!(g.spawn_governed(spec), Err(GovernanceError::Unsupported)));
    }

    #[test]
    fn stub_reap_returns_empty() {
        let g = StubProcessGovernor::new();
        assert!(g.reap().is_empty());
    }

    #[test]
    fn stub_signal_is_noop() {
        let g = StubProcessGovernor::new();
        g.signal(12345, Signal::Term); // 不 panic 即通过
    }

    #[test]
    fn cgroup_limits_default_all_none() {
        let lim = CgroupLimits::default();
        assert!(lim.cpu_max_percent.is_none());
        assert!(lim.mem_max_bytes.is_none());
        assert!(lim.pids_max.is_none());
        assert!(lim.io_weight.is_none());
    }

    #[test]
    fn sandbox_spec_default_all_false() {
        let s = SandboxSpec::default();
        assert!(!s.pid_ns && !s.mount_ns && !s.net_ns && !s.uts_ns && !s.ipc_ns);
    }

    #[test]
    fn governed_spawn_spec_base_default() {
        let spec = GovernedSpawnSpec::default();
        assert!(spec.limits.is_none());
        assert!(spec.sandbox.is_none());
        assert!(spec.seccomp.is_none());
    }
}
