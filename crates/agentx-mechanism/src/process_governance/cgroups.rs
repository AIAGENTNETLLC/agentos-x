//! cgroup v2 资源配额应用（Linux 专属）。
//!
//! # 设计原则
//! * 仅用 `std::fs` 写 `/sys/fs/cgroup/` 文件，**不引入额外 crate**（cgroups-rs 等），
//!   保持 Cargo.toml 零新增依赖。
//! * 每次 `apply_cgroup_limits` 为调用方的子进程新建独立 scope cgroup；
//!   scope 路径形如 `/sys/fs/cgroup/agentx-<pid>.scope/`。
//! * cgroup v2 统一层级（unified hierarchy）要求：挂载点必须是 `cgroup2`；
//!   本模块不做挂载，仅写文件——宿主内核必须已挂载 cgroupv2（Linux 5.2+ 默认）。
//! * 所有写操作失败时返回 `GovernanceError::Failed`，附带文件路径与 OS 错误。
//! * 宿主进程需有写 `/sys/fs/cgroup/` 的权限（root 或 systemd delegation）。
//!
//! # cgroup v2 文件语义
//! | 文件          | 格式                     | 说明                              |
//! |--------------|--------------------------|-----------------------------------|
//! | `cpu.max`    | `"<quota_us> <period_us>"` 或 `"max <period_us>"` | cpu 时间配额；`max` = 不限 |
//! | `memory.max` | 字节数或 `"max"`         | 内存硬上限                        |
//! | `pids.max`   | 正整数或 `"max"`         | cgroup 内最大 pid 数              |
//! | `io.weight`  | `"default <weight>"`     | I/O 权重，范围 1–10000            |
//! | `cgroup.procs` | pid（换行分隔）          | 把进程加入 cgroup                 |

#[cfg(target_os = "linux")]
use std::{
    fs,
    io,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
use super::{CgroupLimits, GovernanceError};

// ─── 常量 ───────────────────────────────────────────────────────────────────────

/// cgroup v2 统一层级根挂载点（内核默认值）。
#[cfg(target_os = "linux")]
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// cpu.max 的默认周期（100 ms，100000 µs），与 Linux 默认一致。
#[cfg(target_os = "linux")]
const CPU_PERIOD_US: u64 = 100_000;

// ─── 公开 API ────────────────────────────────────────────────────────────────────

/// 为指定 `pid` 新建 cgroup scope，写入 `limits` 中各项限制，
/// 并把 `pid` 移入该 cgroup。
///
/// # 参数
/// * `pid`    — 已 spawn 的子进程 PID。
/// * `limits` — [`CgroupLimits`] 资源限额；`None` 字段表示跳过对应文件写入。
///
/// # 返回
/// 成功返回新建 cgroup 的路径（供调用方后续清理），失败返回 [`GovernanceError::Failed`]。
///
/// # 错误情形
/// * cgroupv2 根目录不存在或无写权限 → `Failed`。
/// * 对应资源控制器未在父 cgroup 启用（`cgroup.subtree_control` 缺少 `+cpu` 等）→ `Failed`。
#[cfg(target_os = "linux")]
pub fn apply_cgroup_limits(
    pid: u32,
    limits: &CgroupLimits,
) -> Result<PathBuf, GovernanceError> {
    let scope_name = format!("agentx-{}.scope", pid);
    let cgroup_path = PathBuf::from(CGROUP_ROOT).join(&scope_name);

    // 1. 新建 cgroup 目录（内核在 cgroupfs 上响应 mkdir 即建立 cgroup）。
    fs::create_dir(&cgroup_path).map_err(|e| {
        GovernanceError::Failed(format!(
            "create cgroup dir {}: {}",
            cgroup_path.display(),
            e
        ))
    })?;

    // 2. 逐项写入资源限制文件。
    if let Some(cpu_pct) = limits.cpu_max_percent {
        write_cpu_max(&cgroup_path, cpu_pct)?;
    }
    if let Some(mem_bytes) = limits.mem_max_bytes {
        write_memory_max(&cgroup_path, mem_bytes)?;
    }
    if let Some(pids) = limits.pids_max {
        write_pids_max(&cgroup_path, pids)?;
    }
    if let Some(weight) = limits.io_weight {
        write_io_weight(&cgroup_path, weight)?;
    }

    // 3. 把子进程加入 cgroup（写 pid 到 cgroup.procs）。
    write_cgroup_procs(&cgroup_path, pid)?;

    Ok(cgroup_path)
}

/// 删除指定 cgroup 目录（子进程退出后清理调用）。
///
/// cgroup v2 要求目录内无进程才可 `rmdir`；调用方应确保子进程已退出。
/// 删除失败时**静默**（cgroup 已由内核自动回收、或目录不存在）。
#[cfg(target_os = "linux")]
pub fn cleanup_cgroup(cgroup_path: &Path) {
    let _ = fs::remove_dir(cgroup_path);
}

// ─── 内部写入助手 ─────────────────────────────────────────────────────────────────

/// 写 `cpu.max`。
///
/// cgroup v2 `cpu.max` 格式：`"<quota_us> <period_us>"`。
/// `cpu_max_percent` 100 = 1 个 CPU 满核。允许超过 100（多核场景：200 = 2 核）。
/// 换算：`quota_us = cpu_max_percent * CPU_PERIOD_US / 100`。
/// 若 `cpu_max_percent == 0` 写 `"max 100000"`（不限）。
#[cfg(target_os = "linux")]
fn write_cpu_max(cgroup: &Path, cpu_max_percent: u32) -> Result<(), GovernanceError> {
    let content = if cpu_max_percent == 0 {
        format!("max {}", CPU_PERIOD_US)
    } else {
        let quota_us = (cpu_max_percent as u64) * CPU_PERIOD_US / 100;
        // quota 最小值为 1000 µs（内核拒绝更小的值）。
        let quota_us = quota_us.max(1000);
        format!("{} {}", quota_us, CPU_PERIOD_US)
    };
    write_cgroup_file(cgroup, "cpu.max", &content)
}

/// 写 `memory.max`（字节数）。
#[cfg(target_os = "linux")]
fn write_memory_max(cgroup: &Path, mem_max_bytes: u64) -> Result<(), GovernanceError> {
    write_cgroup_file(cgroup, "memory.max", &mem_max_bytes.to_string())
}

/// 写 `pids.max`。
#[cfg(target_os = "linux")]
fn write_pids_max(cgroup: &Path, pids_max: u32) -> Result<(), GovernanceError> {
    write_cgroup_file(cgroup, "pids.max", &pids_max.to_string())
}

/// 写 `io.weight`。
///
/// cgroup v2 `io.weight` 格式：`"default <weight>"`，权重范围 1–10000。
/// 写入前 clamp 到合法范围。
#[cfg(target_os = "linux")]
fn write_io_weight(cgroup: &Path, io_weight: u16) -> Result<(), GovernanceError> {
    // clamp 到内核接受范围 [1, 10000]。
    let weight = (io_weight as u32).clamp(1, 10_000);
    write_cgroup_file(cgroup, "io.weight", &format!("default {}", weight))
}

/// 把 `pid` 写入 `cgroup.procs`，使子进程受该 cgroup 控制。
#[cfg(target_os = "linux")]
fn write_cgroup_procs(cgroup: &Path, pid: u32) -> Result<(), GovernanceError> {
    write_cgroup_file(cgroup, "cgroup.procs", &pid.to_string())
}

/// 向 cgroup 目录下的指定文件写入内容（原子 write，不 append）。
#[cfg(target_os = "linux")]
fn write_cgroup_file(cgroup: &Path, filename: &str, content: &str) -> Result<(), GovernanceError> {
    let file_path = cgroup.join(filename);
    fs::write(&file_path, content).map_err(|e| map_write_error(&file_path, e))
}

/// 把 `io::Error` 转为带路径上下文的 [`GovernanceError::Failed`]。
#[cfg(target_os = "linux")]
fn map_write_error(path: &Path, e: io::Error) -> GovernanceError {
    GovernanceError::Failed(format!("write {}: {}", path.display(), e))
}

// ─── 单元测试 ─────────────────────────────────────────────────────────────────────
// 注意：这些测试依赖真实 cgroupv2 文件系统（Linux root / systemd delegation）。
// macOS / CI 无 cgroup → 整个 mod 在 #[cfg(target_os="linux")] 内，不编译。
// 宇机 Linux 上以 root 或 delegation 权限运行 `cargo test -p agentx-mechanism` 验证。

#[cfg(all(target_os = "linux", test))]
mod tests {
    use super::*;

    /// 验证 cpu.max 格式：100% → "100000 100000"
    #[test]
    fn cpu_max_format_100pct() {
        // 用临时目录模拟 cgroup 路径（不需要真实 cgroupfs）。
        let dir = tempfile_cpu_max_dir();
        // 直接调内部函数（白盒）。
        let cgroup = Path::new(&dir);
        // 创建占位文件（真实 cgroupfs 下内核已存在；这里 mock）。
        fs::write(cgroup.join("cpu.max"), "max 100000").unwrap();
        write_cpu_max(cgroup, 100).unwrap();
        let content = fs::read_to_string(cgroup.join("cpu.max")).unwrap();
        assert_eq!(content.trim(), "100000 100000");
        fs::remove_dir_all(cgroup).ok();
    }

    /// 验证 cpu_max_percent=0 写入 "max 100000"（不限）。
    #[test]
    fn cpu_max_format_zero_pct() {
        let dir = tempfile_cpu_max_dir();
        let cgroup = Path::new(&dir);
        fs::write(cgroup.join("cpu.max"), "").unwrap();
        write_cpu_max(cgroup, 0).unwrap();
        let content = fs::read_to_string(cgroup.join("cpu.max")).unwrap();
        assert_eq!(content.trim(), "max 100000");
        fs::remove_dir_all(cgroup).ok();
    }

    /// 验证 io.weight clamp：0 → 1，10001 → 10000。
    #[test]
    fn io_weight_clamp() {
        let dir = tempfile_cpu_max_dir();
        let cgroup = Path::new(&dir);
        fs::write(cgroup.join("io.weight"), "").unwrap();
        // weight=0 clamp to 1
        write_io_weight(cgroup, 0).unwrap();
        let content = fs::read_to_string(cgroup.join("io.weight")).unwrap();
        assert_eq!(content.trim(), "default 1");
        // weight=10001 (u16 max = 65535) clamp to 10000
        write_io_weight(cgroup, 10_001).unwrap();
        let content = fs::read_to_string(cgroup.join("io.weight")).unwrap();
        assert_eq!(content.trim(), "default 10000");
        fs::remove_dir_all(cgroup).ok();
    }

    // 辅助：在 /tmp 下建临时目录，返回路径字符串。
    fn tempfile_cpu_max_dir() -> String {
        // 每次调用唯一目录（避免并行测试共享目录 + 互相 remove_dir_all 竞争）。
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = format!("/tmp/agentx-cgroup-test-{}-{}", std::process::id(), n);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
