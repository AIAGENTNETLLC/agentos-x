//! Linux 命名空间隔离实现。
//!
//! 按 [`SandboxSpec`] 中启用的字段，在子进程 `execve` 前调用 `unshare(2)` 进入新命名空间。
//! 隔离靠 `std::os::unix::process::CommandExt::pre_exec`——在 fork 后、exec 前的子进程侧执行，
//! 不影响父进程的命名空间。
//!
//! # 支持的命名空间
//!
//! | 字段          | CLONE 标志              | 内核最低要求   |
//! |-------------|-------------------------|-----------|
//! | `pid_ns`    | `CLONE_NEWPID`          | ≥ 3.8     |
//! | `mount_ns`  | `CLONE_NEWNS`           | ≥ 2.4.19  |
//! | `net_ns`    | `CLONE_NEWNET`          | ≥ 2.6.24  |
//! | `uts_ns`    | `CLONE_NEWUTS`          | ≥ 2.6.19  |
//! | `ipc_ns`    | `CLONE_NEWIPC`          | ≥ 2.6.19  |
//!
//! # 权限
//!
//! `CAP_SYS_ADMIN` 是在内核 < 3.8 下创建用户命名空间以外的命名空间所必须的 capability。
//! 内核 ≥ 3.8 起，非特权用户可以使用 `CLONE_NEWUSER` + 其余 ns（但本模块不创建用户命名空间）。
//! 在容器内运行时需要 `--privileged` 或对应 capability。
//!
//! # 与 cgroups / seccomp 的顺序
//!
//! `apply_namespace_flags` 在子进程 pre_exec hook 中执行（fork 之后、exec 之前）；
//! cgroup 把 pid 写入 `cgroup.procs` 需要进程已存在，因此 cgroup 限制在父进程 spawn 返回后调用
//! `cgroups::move_pid_to_cgroup`，而命名空间隔离在子进程侧独立生效。两者不冲突。

#[cfg(target_os = "linux")]
pub use linux::{apply_namespace_flags, attach_namespace_sandbox};

#[cfg(target_os = "linux")]
mod linux {
    use nix::sched::CloneFlags;

    use crate::process_governance::{GovernanceError, SandboxSpec};

    /// 将 [`SandboxSpec`] 转换为 nix [`CloneFlags`] 的组合。
    ///
    /// 返回值仅包含 spec 中 `true` 的字段对应的 flag；若全为 `false`，返回空 flags。
    pub fn spec_to_clone_flags(spec: &SandboxSpec) -> CloneFlags {
        let mut flags = CloneFlags::empty();
        if spec.pid_ns {
            flags |= CloneFlags::CLONE_NEWPID;
        }
        if spec.mount_ns {
            flags |= CloneFlags::CLONE_NEWNS;
        }
        if spec.net_ns {
            flags |= CloneFlags::CLONE_NEWNET;
        }
        if spec.uts_ns {
            flags |= CloneFlags::CLONE_NEWUTS;
        }
        if spec.ipc_ns {
            flags |= CloneFlags::CLONE_NEWIPC;
        }
        flags
    }

    /// 在子进程侧（pre_exec hook）调用 `unshare(2)` 进入新命名空间。
    ///
    /// 当 `flags` 为空时，立即返回 `Ok(())`，不触发任何系统调用。
    ///
    /// # 错误
    ///
    /// `unshare` 失败时，返回包含 `errno` 描述的 [`GovernanceError::Failed`]。
    /// pre_exec hook 返回错误会让 `spawn()` 的 `io::Error` 包裹它，再由调用方转成
    /// [`GovernanceError`]。
    ///
    /// # 用法
    ///
    /// ```ignore
    /// // 在父进程配置 Command 时：
    /// use std::os::unix::process::CommandExt;
    /// unsafe {
    ///     cmd.pre_exec(move || {
    ///         apply_namespace_flags(flags)
    ///             .map_err(|e| std::io::Error::other(e.to_string()))
    ///     });
    /// }
    /// ```
    pub fn apply_namespace_flags(flags: CloneFlags) -> Result<(), GovernanceError> {
        if flags.is_empty() {
            return Ok(());
        }
        nix::sched::unshare(flags)
            .map_err(|e| GovernanceError::Failed(format!("unshare({flags:?}) failed: {e}")))?;
        Ok(())
    }

    /// 将 [`SandboxSpec`] 绑定到 [`std::process::Command`]，通过 `pre_exec` hook 完成命名空间隔离。
    ///
    /// 此函数在父进程调用，只修改 Command 的 pre_exec 回调表，不立即执行 unshare。
    /// 真正的 `unshare(2)` 发生在 `Command::spawn()` 内 fork 之后、execve 之前的子进程上下文。
    ///
    /// # Safety
    ///
    /// `pre_exec` 在 `fork` 后单线程上下文执行。本回调只调用 `unshare(2)`（async-signal-safe
    /// 的系统调用），不分配堆内存、不持有互斥锁，满足 `pre_exec` 安全使用要求。
    ///
    /// # 返回
    ///
    /// `Ok(())` 若 spec 有效（包括全 false 的情况——no-op）；
    /// 不可能在此时返回错误，错误推迟到 `spawn()` 触发。
    pub fn attach_namespace_sandbox(
        cmd: &mut std::process::Command,
        spec: &SandboxSpec,
    ) -> Result<(), GovernanceError> {
        let flags = spec_to_clone_flags(spec);
        if flags.is_empty() {
            // 没有任何命名空间隔离需求，跳过 pre_exec 注册。
            return Ok(());
        }

        use std::os::unix::process::CommandExt;
        // SAFETY: pre_exec 在 fork 后单线程上下文运行；unshare 是 async-signal-safe syscall。
        unsafe {
            cmd.pre_exec(move || {
                apply_namespace_flags(flags)
                    .map_err(|e| std::io::Error::other(e.to_string()))
            });
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::process_governance::SandboxSpec;

        #[test]
        fn empty_spec_gives_empty_flags() {
            let spec = SandboxSpec::default();
            assert!(spec_to_clone_flags(&spec).is_empty());
        }

        #[test]
        fn pid_ns_flag_set() {
            let spec = SandboxSpec {
                pid_ns: true,
                ..Default::default()
            };
            let flags = spec_to_clone_flags(&spec);
            assert!(flags.contains(CloneFlags::CLONE_NEWPID));
            assert!(!flags.contains(CloneFlags::CLONE_NEWNET));
        }

        #[test]
        fn all_ns_flags_set() {
            let spec = SandboxSpec {
                pid_ns: true,
                mount_ns: true,
                net_ns: true,
                uts_ns: true,
                ipc_ns: true,
            };
            let flags = spec_to_clone_flags(&spec);
            assert!(flags.contains(CloneFlags::CLONE_NEWPID));
            assert!(flags.contains(CloneFlags::CLONE_NEWNS));
            assert!(flags.contains(CloneFlags::CLONE_NEWNET));
            assert!(flags.contains(CloneFlags::CLONE_NEWUTS));
            assert!(flags.contains(CloneFlags::CLONE_NEWIPC));
        }

        #[test]
        fn apply_empty_flags_is_noop() {
            // 不发出任何系统调用，纯逻辑路径。
            let result = apply_namespace_flags(CloneFlags::empty());
            assert!(result.is_ok());
        }
    }
}
