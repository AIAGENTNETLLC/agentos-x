//! AgentX-as-PID1 启动入口（模型 B·OS 镜像）。
//!
//! 把 T1 进程治理（LinuxProcessGovernor）+ T2 服务治理（ServiceSupervisor）+ T4 InitRunner/
//! init_pid1 接成可运行的 **init**：作为 PID1 boot 起整机服务、监督自愈、收割全机孤儿、
//! SIGTERM 优雅关停。容器/VM 里以本入口为 entrypoint 即让 AgentX 真当一回 PID1。
//!
//! **Linux 专属**（cfg linux·依赖 cgroups/ns/PID1 机制）；非 Linux 给桩。

use std::path::Path;

/// 服务声明（manifest 配置项·serde 映射到 soul ServiceUnit）。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ServiceConfig {
    pub name: String,
    /// 可执行文件路径。
    pub exec: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub envs: Vec<(String, String)>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// 依赖的服务名（需先起）。
    #[serde(default)]
    pub after: Vec<String>,
    /// 重启策略："never" | "always" | "on_failure"（默认 on_failure）。
    #[serde(default)]
    pub restart: Option<String>,
    /// 可选 cpu 限额百分比（cgroups v2）。
    #[serde(default)]
    pub cpu_max_percent: Option<u32>,
    /// 可选内存上限字节（cgroups v2）。
    #[serde(default)]
    pub mem_max_bytes: Option<u64>,
}

/// 整机服务清单（manifest 文件根·像 systemd default.target）。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ManifestConfig {
    pub services: Vec<ServiceConfig>,
}

impl ManifestConfig {
    /// 从 JSON 文件加载（product 层 fs·init 启动期一次性读）。
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("read manifest {}: {e}", path.display()))?;
        serde_json::from_str(&raw).map_err(|e| format!("parse manifest: {e}"))
    }
}

#[cfg(target_os = "linux")]
mod linux_init {
    use super::{ManifestConfig, ServiceConfig};
    use agentx_mechanism::init_pid1;
    use agentx_mechanism::process::SpawnSpec;
    use agentx_mechanism::process_governance::{
        CgroupLimits, GovernedSpawnSpec, LinuxProcessGovernor,
    };
    use agentx_soul::init_runner::{InitRunner, SystemManifest};
    use agentx_soul::service_supervisor::{RestartPolicy, ServiceUnit};
    use std::path::PathBuf;
    use std::time::Duration;

    fn restart_policy(s: &Option<String>) -> RestartPolicy {
        match s.as_deref() {
            Some("never") => RestartPolicy::Never,
            Some("always") => RestartPolicy::Always,
            _ => RestartPolicy::OnFailure { max_retries: 5 },
        }
    }

    fn service_unit(cfg: ServiceConfig) -> ServiceUnit {
        let limits = if cfg.cpu_max_percent.is_some() || cfg.mem_max_bytes.is_some() {
            Some(CgroupLimits {
                cpu_max_percent: cfg.cpu_max_percent,
                mem_max_bytes: cfg.mem_max_bytes,
                pids_max: None,
                io_weight: None,
            })
        } else {
            None
        };
        ServiceUnit {
            name: cfg.name,
            spawn: GovernedSpawnSpec {
                base: SpawnSpec {
                    program: Some(PathBuf::from(cfg.exec)),
                    args: cfg.args,
                    envs: cfg.envs,
                    null_stdio: false,
                    cwd: cfg.cwd.map(PathBuf::from),
                },
                limits,
                sandbox: None,
                seccomp: None,
            },
            restart: restart_policy(&cfg.restart),
            after: cfg.after,
        }
    }

    /// 作为 PID1 运行：装 init 信号 → boot 整机服务 → 监督回路（reap 全机孤儿 + 自愈）
    /// → SIGTERM 优雅关停。本函数不返回直到收到关停信号。
    pub fn run_init(manifest: ManifestConfig) -> Result<(), String> {
        let governor = LinuxProcessGovernor::new();
        init_pid1::install_init_signal_handlers().map_err(|e| e.to_string())?;

        let sys = SystemManifest {
            services: manifest.services.into_iter().map(service_unit).collect(),
        };
        let mut init = InitRunner::new(&governor);
        init.boot(sys)?;
        eprintln!("[agentx-init] booted; running as PID {}", std::process::id());

        loop {
            if init_pid1::shutdown_requested() {
                eprintln!("[agentx-init] shutdown requested; stopping services");
                init.shutdown();
                break;
            }
            // 监督已托管服务（reap 退出 + 按策略自愈）。
            init.tick();
            // PID1 特权：收割全机孤儿（非 tracked 的也要 reap，否则僵尸堆积）。
            let _ = init_pid1::reap_all_orphans();
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    }
}

/// 作为 PID1 运行（Linux）；非 Linux 返回不支持。
pub fn run_init(manifest_path: &Path) -> Result<(), String> {
    let manifest = ManifestConfig::load(manifest_path)?;
    #[cfg(target_os = "linux")]
    {
        linux_init::run_init(manifest)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = manifest;
        Err("AgentX-as-PID1 init only runs on Linux".to_string())
    }
}
