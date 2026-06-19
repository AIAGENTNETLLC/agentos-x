// seccomp-BPF 过滤器安装实现（Linux 专属）。
//
// 依赖：seccompiler = "0.4"（Apache-2.0，Firecracker 同源）。
//
// 使用路径：
//   父进程在 `std::process::Command::pre_exec` 的 unsafe 闭包中调用 `install_seccomp`，
//   该闭包在子进程 fork 后、exec 前执行。pre_exec 内处于 async-signal-safe 约束，
//   但 seccompiler 的 apply_filter 只发出 prctl(2) 系统调用，符合该要求。
//
// default_deny=true  → mismatch_action = KillProcess（允许列表外的 syscall 直接杀进程）
// default_deny=false → mismatch_action = Allow（仅做监控/审计用途，不拦截）
//
// allow_syscalls：白名单 syscall 名字符串列表，经 `syscall_name_to_nr` 解析为 i64 号，
//   以空 Vec<SeccompRule>（无条件放行）插入过滤规则表。
//   未知 syscall 名返回 GovernanceError::Failed，不静默跳过。

use std::collections::BTreeMap;
use std::convert::TryInto;

use seccompiler::{apply_filter, BpfProgram, SeccompAction, SeccompFilter};

use super::GovernanceError;

/// 将 syscall 名字符串映射到当前平台的 syscall 号（i64）。
///
/// 仅覆盖 AgentX 进程沙箱常用集合；未列出的返回 `None`。
/// 如需扩展，在此表追加条目即可，其余逻辑不变。
///
/// 注意：syscall 号是 x86_64 ABI 下的值；aarch64 / riscv64 号不同。
/// seccompiler 会在 BPF 程序头部插入 arch 校验指令，不匹配则 SIGSYS，
/// 所以此映射表只在对应 arch 生效时才被使用（见 `install_seccomp` 内的
/// `std::env::consts::ARCH.try_into()` 运行时 arch 检测）。
/// 若将来要支持交叉 arch 沙箱，需按目标 arch 维护独立映射表。
#[allow(clippy::too_many_lines)]
fn syscall_name_to_nr(name: &str) -> Option<i64> {
    // 以 x86_64 libc 常量为基准；aarch64/riscv64 运行时编译器会用对应 arch 的 libc::SYS_* 值。
    // cfg 分支仅影响常量值，逻辑结构不变。
    let nr: i64 = match name {
        // ── 基础 I/O ──────────────────────────────────────────────────────────
        "read"             => libc::SYS_read,
        "write"            => libc::SYS_write,
        "pread64"          => libc::SYS_pread64,
        "pwrite64"         => libc::SYS_pwrite64,
        "readv"            => libc::SYS_readv,
        "writev"           => libc::SYS_writev,
        "close"            => libc::SYS_close,
        "lseek"            => libc::SYS_lseek,
        "ioctl"            => libc::SYS_ioctl,
        "fcntl"            => libc::SYS_fcntl,
        "fstat"            => libc::SYS_fstat,
        "stat"             => libc::SYS_stat,
        "lstat"            => libc::SYS_lstat,
        "newfstatat"       => libc::SYS_newfstatat,
        "statx"            => libc::SYS_statx,
        // ── 文件系统 ─────────────────────────────────────────────────────────
        "open"             => libc::SYS_open,
        "openat"           => libc::SYS_openat,
        "creat"            => libc::SYS_creat,
        "unlink"           => libc::SYS_unlink,
        "unlinkat"         => libc::SYS_unlinkat,
        "rename"           => libc::SYS_rename,
        "renameat"         => libc::SYS_renameat,
        "renameat2"        => libc::SYS_renameat2,
        "mkdir"            => libc::SYS_mkdir,
        "mkdirat"          => libc::SYS_mkdirat,
        "rmdir"            => libc::SYS_rmdir,
        "getdents"         => libc::SYS_getdents,
        "getdents64"       => libc::SYS_getdents64,
        "getcwd"           => libc::SYS_getcwd,
        "chdir"            => libc::SYS_chdir,
        "fchdir"           => libc::SYS_fchdir,
        "access"           => libc::SYS_access,
        "faccessat"        => libc::SYS_faccessat,
        "readlink"         => libc::SYS_readlink,
        "readlinkat"       => libc::SYS_readlinkat,
        "truncate"         => libc::SYS_truncate,
        "ftruncate"        => libc::SYS_ftruncate,
        "chmod"            => libc::SYS_chmod,
        "fchmod"           => libc::SYS_fchmod,
        "chown"            => libc::SYS_chown,
        "fchown"           => libc::SYS_fchown,
        "link"             => libc::SYS_link,
        "linkat"           => libc::SYS_linkat,
        "symlink"          => libc::SYS_symlink,
        "symlinkat"        => libc::SYS_symlinkat,
        // ── 内存管理 ─────────────────────────────────────────────────────────
        "mmap"             => libc::SYS_mmap,
        "munmap"           => libc::SYS_munmap,
        "mprotect"         => libc::SYS_mprotect,
        "madvise"          => libc::SYS_madvise,
        "mremap"           => libc::SYS_mremap,
        "brk"              => libc::SYS_brk,
        // ── 进程 / 线程 ───────────────────────────────────────────────────────
        "clone"            => libc::SYS_clone,
        "clone3"           => libc::SYS_clone3,
        "fork"             => libc::SYS_fork,
        "vfork"            => libc::SYS_vfork,
        "execve"           => libc::SYS_execve,
        "execveat"         => libc::SYS_execveat,
        "exit"             => libc::SYS_exit,
        "exit_group"       => libc::SYS_exit_group,
        "wait4"            => libc::SYS_wait4,
        "waitid"           => libc::SYS_waitid,
        "getpid"           => libc::SYS_getpid,
        "gettid"           => libc::SYS_gettid,
        "getppid"          => libc::SYS_getppid,
        "getpgrp"          => libc::SYS_getpgrp,
        "getpgid"          => libc::SYS_getpgid,
        "setpgid"          => libc::SYS_setpgid,
        "setsid"           => libc::SYS_setsid,
        "getuid"           => libc::SYS_getuid,
        "geteuid"          => libc::SYS_geteuid,
        "getgid"           => libc::SYS_getgid,
        "getegid"          => libc::SYS_getegid,
        "getresuid"        => libc::SYS_getresuid,
        "getresgid"        => libc::SYS_getresgid,
        "setuid"           => libc::SYS_setuid,
        "setgid"           => libc::SYS_setgid,
        "setresuid"        => libc::SYS_setresuid,
        "setresgid"        => libc::SYS_setresgid,
        "kill"             => libc::SYS_kill,
        "tgkill"           => libc::SYS_tgkill,
        "tkill"            => libc::SYS_tkill,
        "rt_sigaction"     => libc::SYS_rt_sigaction,
        "rt_sigprocmask"   => libc::SYS_rt_sigprocmask,
        "rt_sigreturn"     => libc::SYS_rt_sigreturn,
        "sigaltstack"      => libc::SYS_sigaltstack,
        "prctl"            => libc::SYS_prctl,
        "arch_prctl"       => libc::SYS_arch_prctl,
        "seccomp"          => libc::SYS_seccomp,
        // ── 网络 ─────────────────────────────────────────────────────────────
        "socket"           => libc::SYS_socket,
        "bind"             => libc::SYS_bind,
        "connect"          => libc::SYS_connect,
        "listen"           => libc::SYS_listen,
        "accept"           => libc::SYS_accept,
        "accept4"          => libc::SYS_accept4,
        "sendto"           => libc::SYS_sendto,
        "recvfrom"         => libc::SYS_recvfrom,
        "sendmsg"          => libc::SYS_sendmsg,
        "recvmsg"          => libc::SYS_recvmsg,
        "setsockopt"       => libc::SYS_setsockopt,
        "getsockopt"       => libc::SYS_getsockopt,
        "getsockname"      => libc::SYS_getsockname,
        "getpeername"      => libc::SYS_getpeername,
        "shutdown"         => libc::SYS_shutdown,
        "socketpair"       => libc::SYS_socketpair,
        "sendfile"         => libc::SYS_sendfile,
        // ── 时间 ─────────────────────────────────────────────────────────────
        "clock_gettime"    => libc::SYS_clock_gettime,
        "clock_getres"     => libc::SYS_clock_getres,
        "clock_nanosleep"  => libc::SYS_clock_nanosleep,
        "gettimeofday"     => libc::SYS_gettimeofday,
        "nanosleep"        => libc::SYS_nanosleep,
        "time"             => libc::SYS_time,
        "timer_create"     => libc::SYS_timer_create,
        "timer_settime"    => libc::SYS_timer_settime,
        "timer_gettime"    => libc::SYS_timer_gettime,
        "timer_delete"     => libc::SYS_timer_delete,
        "timerfd_create"   => libc::SYS_timerfd_create,
        "timerfd_settime"  => libc::SYS_timerfd_settime,
        "timerfd_gettime"  => libc::SYS_timerfd_gettime,
        // ── poll / epoll / select ────────────────────────────────────────────
        "poll"             => libc::SYS_poll,
        "ppoll"            => libc::SYS_ppoll,
        "select"           => libc::SYS_select,
        "pselect6"         => libc::SYS_pselect6,
        "epoll_create"     => libc::SYS_epoll_create,
        "epoll_create1"    => libc::SYS_epoll_create1,
        "epoll_ctl"        => libc::SYS_epoll_ctl,
        "epoll_wait"       => libc::SYS_epoll_wait,
        "epoll_pwait"      => libc::SYS_epoll_pwait,
        // ── 同步原语 ─────────────────────────────────────────────────────────
        "futex"            => libc::SYS_futex,
        // futex_waitv (Linux 5.16+, syscall 449) 与 rseq (Linux 4.20, syscall 334)：
        // libc crate 较旧版本（< 0.2.138）可能尚无这两个常量；
        // 用硬编码数字保证在 libc 0.2.x 系列能编译。
        // 宇机 libc 版本确认 >= 0.2.138 后可改回 libc::SYS_futex_waitv / libc::SYS_rseq。
        // 注：这两个号在 x86_64 和 aarch64 上相同（Linux 统一 ABI）。
        "futex_waitv"      => 449_i64,
        "set_robust_list"  => libc::SYS_set_robust_list,
        "get_robust_list"  => libc::SYS_get_robust_list,
        // ── 文件描述符工具 ──────────────────────────────────────────────────
        "pipe"             => libc::SYS_pipe,
        "pipe2"            => libc::SYS_pipe2,
        "dup"              => libc::SYS_dup,
        "dup2"             => libc::SYS_dup2,
        "dup3"             => libc::SYS_dup3,
        "eventfd"          => libc::SYS_eventfd,
        "eventfd2"         => libc::SYS_eventfd2,
        "signalfd"         => libc::SYS_signalfd,
        "signalfd4"        => libc::SYS_signalfd4,
        "inotify_init"     => libc::SYS_inotify_init,
        "inotify_init1"    => libc::SYS_inotify_init1,
        "inotify_add_watch"=> libc::SYS_inotify_add_watch,
        "inotify_rm_watch" => libc::SYS_inotify_rm_watch,
        // ── 杂项 ─────────────────────────────────────────────────────────────
        "uname"            => libc::SYS_uname,
        "sysinfo"          => libc::SYS_sysinfo,
        "getrlimit"        => libc::SYS_getrlimit,
        "setrlimit"        => libc::SYS_setrlimit,
        "prlimit64"        => libc::SYS_prlimit64,
        "getrusage"        => libc::SYS_getrusage,
        "sched_getaffinity"=> libc::SYS_sched_getaffinity,
        "sched_setaffinity"=> libc::SYS_sched_setaffinity,
        "sched_yield"      => libc::SYS_sched_yield,
        "sched_getparam"   => libc::SYS_sched_getparam,
        "sched_setparam"   => libc::SYS_sched_setparam,
        "sched_getscheduler"=> libc::SYS_sched_getscheduler,
        "sched_setscheduler"=> libc::SYS_sched_setscheduler,
        "getrandom"        => libc::SYS_getrandom,
        "memfd_create"     => libc::SYS_memfd_create,
        "set_tid_address"  => libc::SYS_set_tid_address,
        "restart_syscall"  => libc::SYS_restart_syscall,
        "rseq"             => 334_i64, // Linux 4.20+，同 futex_waitv 原因用硬编码

        _ => return None,
    };
    Some(nr)
}

/// seccomp-BPF 过滤器安装入口。
///
/// # 行为
/// - `profile.default_deny = true`：默认 action = `KillProcess`；
///   `allow_syscalls` 中的名字解析后以 `Allow`（无条件）写入白名单。
/// - `profile.default_deny = false`：默认 action = `Allow`；
///   `allow_syscalls` 忽略（全放行模式下白名单无意义），过滤器为空规则表。
///   此分支实际上等于装一个透传过滤器，主要用于"已安装 seccomp 但不限制"的场景，
///   或作为日后改 `Trap`/`Errno` 统计模式的占位。
///
/// # 错误
/// - `allow_syscalls` 中有未知 syscall 名 → `GovernanceError::Failed`。
/// - seccompiler 构建/转换/安装失败 → `GovernanceError::Failed`。
///
/// # 调用时机
/// 必须在子进程 `exec` **之前**调用（通常在 `Command::pre_exec` 闭包内）。
/// 安装后对当前线程（子进程的主线程）立即生效；exec 覆盖进程映像后过滤器持续有效。
///
/// # 线程安全
/// `apply_filter` 只影响调用线程，不影响父进程其他线程。
pub fn install_seccomp(profile: &super::SeccompProfile) -> Result<(), GovernanceError> {
    let bpf: BpfProgram = if profile.default_deny {
        build_deny_filter(profile)?
    } else {
        // default_allow：装空规则表的透传过滤器。
        // SeccompFilter::new 要求 mismatch_action ≠ match_action，
        // 此处用 Trap 作 match_action（空表永远走 mismatch = Allow）。
        build_allow_all_filter()?
    };

    apply_filter(&bpf).map_err(|e| GovernanceError::Failed(format!("seccomp apply_filter: {e}")))
}

/// 构建 default-deny 过滤器：白名单放行，其余 KillProcess。
fn build_deny_filter(profile: &super::SeccompProfile) -> Result<BpfProgram, GovernanceError> {
    let mut rules: BTreeMap<i64, Vec<seccompiler::SeccompRule>> = BTreeMap::new();

    for name in &profile.allow_syscalls {
        let nr = syscall_name_to_nr(name.as_str()).ok_or_else(|| {
            GovernanceError::Failed(format!(
                "seccomp: 未知 syscall 名 '{name}'，无法建立白名单；\
                 请在 seccomp.rs::syscall_name_to_nr 添加映射或从白名单移除"
            ))
        })?;
        // 空 Vec<SeccompRule> = 无条件放行（match_action = Allow）
        rules.entry(nr).or_default();
    }

    let arch: seccompiler::TargetArch =
        std::env::consts::ARCH.try_into().map_err(|_| {
            GovernanceError::Failed(format!(
                "seccomp: 当前 arch '{}' 不被 seccompiler 支持",
                std::env::consts::ARCH
            ))
        })?;

    let filter = SeccompFilter::new(
        rules,
        SeccompAction::KillProcess, // mismatch：不在白名单 → 杀进程
        SeccompAction::Allow,       // match：在白名单 → 放行
        arch,
    )
    .map_err(|e| GovernanceError::Failed(format!("SeccompFilter::new: {e}")))?;

    let bpf: BpfProgram = filter
        .try_into()
        .map_err(|e| GovernanceError::Failed(format!("SeccompFilter→BpfProgram: {e}")))?;

    Ok(bpf)
}

/// 构建 default-allow 透传过滤器（空规则表，mismatch=Allow）。
///
/// seccompiler 要求 mismatch_action ≠ match_action，
/// 此处以 `Trap` 作 match_action（空表里永远不会匹配任何规则，
/// 所以实际只走 mismatch=Allow，Trap 永不触发）。
fn build_allow_all_filter() -> Result<BpfProgram, GovernanceError> {
    let arch: seccompiler::TargetArch =
        std::env::consts::ARCH.try_into().map_err(|_| {
            GovernanceError::Failed(format!(
                "seccomp: 当前 arch '{}' 不被 seccompiler 支持",
                std::env::consts::ARCH
            ))
        })?;

    let filter = SeccompFilter::new(
        BTreeMap::new(),
        SeccompAction::Allow, // mismatch：空表所有 syscall 走此分支 → Allow
        SeccompAction::Trap,  // match：占位，空表永不触发
        arch,
    )
    .map_err(|e| GovernanceError::Failed(format!("SeccompFilter::new (allow-all): {e}")))?;

    let bpf: BpfProgram = filter
        .try_into()
        .map_err(|e| GovernanceError::Failed(format!("SeccompFilter→BpfProgram (allow-all): {e}")))?;

    Ok(bpf)
}

// ─── 单元测试（cfg(linux) 内，宇上真跑） ─────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_governance::SeccompProfile;

    /// 构建阶段：default_deny=true，空白名单不报错（过滤器合法，只是什么都杀）。
    #[test]
    fn build_deny_empty_allowlist_ok() {
        let profile = SeccompProfile {
            default_deny: true,
            allow_syscalls: vec![],
        };
        // 只测构建，不 apply（apply 会影响当前进程后续 syscall）。
        let result = build_deny_filter(&profile);
        assert!(result.is_ok(), "空白名单 deny filter 构建应成功: {:?}", result);
    }

    /// 构建阶段：已知 syscall 名列表能正常解析并构建。
    #[test]
    fn build_deny_known_syscalls_ok() {
        let profile = SeccompProfile {
            default_deny: true,
            allow_syscalls: vec![
                "read".into(),
                "write".into(),
                "close".into(),
                "exit_group".into(),
                "mmap".into(),
                "futex".into(),
            ],
        };
        let result = build_deny_filter(&profile);
        assert!(result.is_ok(), "已知 syscall 白名单 deny filter 构建应成功: {:?}", result);
    }

    /// 构建阶段：未知 syscall 名应返回 GovernanceError::Failed。
    #[test]
    fn build_deny_unknown_syscall_returns_error() {
        let profile = SeccompProfile {
            default_deny: true,
            allow_syscalls: vec!["totally_fake_syscall_xyz".into()],
        };
        let result = build_deny_filter(&profile);
        assert!(
            matches!(result, Err(GovernanceError::Failed(_))),
            "未知 syscall 名应返回 Failed，实际: {:?}",
            result
        );
    }

    /// 构建阶段：default_allow 透传过滤器能正常构建。
    #[test]
    fn build_allow_all_filter_ok() {
        let result = build_allow_all_filter();
        assert!(result.is_ok(), "allow-all filter 构建应成功: {:?}", result);
    }

    /// install_seccomp：default_deny=false 不报错（透传过滤器装到本线程）。
    ///
    /// 注意：此测试会在本线程装 seccomp 过滤器（mismatch=Allow，完全透传），
    /// 对当前线程后续 syscall 无影响，安全可运行。
    #[test]
    fn install_allow_all_does_not_error() {
        let profile = SeccompProfile {
            default_deny: false,
            allow_syscalls: vec![],
        };
        // 在独立线程装，避免影响测试进程主线程。
        let result = std::thread::spawn(move || install_seccomp(&profile))
            .join()
            .expect("线程 panic");
        assert!(result.is_ok(), "install allow-all seccomp 应成功: {:?}", result);
    }

    /// syscall_name_to_nr：抽查几个常用映射。
    #[test]
    fn syscall_name_mapping_spot_check() {
        assert_eq!(syscall_name_to_nr("read"),       Some(libc::SYS_read));
        assert_eq!(syscall_name_to_nr("write"),      Some(libc::SYS_write));
        assert_eq!(syscall_name_to_nr("exit_group"), Some(libc::SYS_exit_group));
        assert_eq!(syscall_name_to_nr("openat"),     Some(libc::SYS_openat));
        assert_eq!(syscall_name_to_nr("futex"),      Some(libc::SYS_futex));
        assert_eq!(syscall_name_to_nr("__no_exist"), None);
    }
}
