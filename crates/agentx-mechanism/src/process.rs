//! 机制层进程控制窄口。
//!
//! AgentX 三层依赖铁律：只有 mechanism 层准碰 `libc` 信号与 `std::process::Command`。runtime
//! 的进程存活检测 / 信号 / spawn 都经此 trait，soul 与 product 编排层不直接出现 `libc::kill`
//! 或 `Command`。pidfile 的内容读写归 [`crate::state_store`]（fs），本模块只管进程本身。

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("spawn failed: {0}")]
    Spawn(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

/// spawn 子进程规格。`program == None` 表示用当前可执行文件（`current_exe`）。
#[derive(Debug, Clone, Default)]
pub struct SpawnSpec {
    pub program: Option<PathBuf>,
    pub args: Vec<String>,
    pub envs: Vec<(String, String)>,
    /// stdin/out/err 重定向到 null（daemon detach 场景）。
    pub null_stdio: bool,
    /// 工作目录（仅 run_capture 用；None 表示继承当前）。
    pub cwd: Option<PathBuf>,
}

/// run_capture 的运行结果（运行+等待+捕获 stdout/stderr/退出码）。
#[derive(Debug, Clone)]
pub struct CapturedOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    pub success: bool,
}

/// 进程是否存活（`libc::kill(pid, 0)`）。自由函数，供静态助手与 trait 实现复用。
pub fn is_pid_alive(pid: u32) -> bool {
    // SAFETY: kill(pid, 0) 不发信号，仅探测进程存在性/权限，无副作用。
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

/// 进程控制窄口。soul/product 经此操作进程，不直接 `libc`/`Command`。
pub trait ProcessControl: Send + Sync {
    fn is_alive(&self, pid: u32) -> bool;
    fn signal(&self, pid: u32, signal: Signal);
    /// spawn 并 detach（`mem::forget` child），返回子进程 pid。
    fn spawn_detached(&self, spec: SpawnSpec) -> Result<u32, ProcessError>;
    /// 运行子进程并**等待完成**，捕获 stdout/stderr/退出码（command/health 执行用）。
    fn run_capture(&self, spec: SpawnSpec) -> Result<CapturedOutput, ProcessError>;
    fn current_pid(&self) -> u32;
}

/// Linux/Unix 进程控制实现（默认）。
pub struct LinuxProcessControl;

impl LinuxProcessControl {
    pub fn new() -> Self {
        Self
    }
}

impl Default for LinuxProcessControl {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessControl for LinuxProcessControl {
    fn is_alive(&self, pid: u32) -> bool {
        is_pid_alive(pid)
    }

    fn signal(&self, pid: u32, signal: Signal) {
        let sig = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: 向目标 pid 发标准终止信号；失败（进程已退/无权限）静默，与原 runtime 行为一致。
        unsafe {
            libc::kill(pid as i32, sig);
        }
    }

    fn spawn_detached(&self, spec: SpawnSpec) -> Result<u32, ProcessError> {
        use std::process::{Command, Stdio};
        let program = match spec.program {
            Some(p) => p,
            None => std::env::current_exe().map_err(|e| ProcessError::Spawn(e.to_string()))?,
        };
        let mut command = Command::new(program);
        command.args(&spec.args);
        for (k, v) in &spec.envs {
            command.env(k, v);
        }
        if spec.null_stdio {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        let child = command.spawn().map_err(|e| ProcessError::Spawn(e.to_string()))?;
        let pid = child.id();
        // daemon detach：父不再持有 Child handle（不 wait、不 kill on drop）。
        std::mem::forget(child);
        Ok(pid)
    }

    fn run_capture(&self, spec: SpawnSpec) -> Result<CapturedOutput, ProcessError> {
        use std::process::Command;
        let program = match spec.program {
            Some(p) => p,
            None => std::env::current_exe().map_err(|e| ProcessError::Spawn(e.to_string()))?,
        };
        let mut command = Command::new(program);
        command.args(&spec.args);
        for (k, v) in &spec.envs {
            command.env(k, v);
        }
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        let output = command.output().map_err(|e| ProcessError::Spawn(e.to_string()))?;
        Ok(CapturedOutput {
            stdout: output.stdout,
            stderr: output.stderr,
            exit_code: output.status.code(),
            success: output.status.success(),
        })
    }

    fn current_pid(&self) -> u32 {
        std::process::id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive() {
        assert!(is_pid_alive(std::process::id()));
        assert!(LinuxProcessControl::new().is_alive(std::process::id()));
    }

    #[test]
    fn nonexistent_pid_is_not_alive() {
        assert!(!is_pid_alive(9_999_999));
    }

    #[test]
    fn current_pid_matches() {
        assert_eq!(LinuxProcessControl::new().current_pid(), std::process::id());
    }

    #[test]
    fn spawn_detached_returns_real_pid() {
        let ctl = LinuxProcessControl::new();
        // /usr/bin/true 在 Linux/macOS 都存在，立即退出。
        let pid = ctl
            .spawn_detached(SpawnSpec {
                program: Some(PathBuf::from("/usr/bin/true")),
                args: vec![],
                envs: vec![],
                null_stdio: true,
                cwd: None,
            })
            .expect("spawn /usr/bin/true");
        assert!(pid > 0);
    }

    #[test]
    fn run_capture_collects_stdout_and_exit() {
        let ctl = LinuxProcessControl::new();
        // /bin/echo 输出 hi，退出 0。
        let out = ctl
            .run_capture(SpawnSpec {
                program: Some(PathBuf::from("/bin/echo")),
                args: vec!["hi".to_string()],
                envs: vec![],
                null_stdio: false,
                cwd: None,
            })
            .expect("run /bin/echo");
        assert!(out.success);
        assert_eq!(out.exit_code, Some(0));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
    }
}
