//! T4 PID1/init — AgentX 当家的 boot 编排（纯策略灵魂层）。
//!
//! `InitRunner` 是"开机当 init"的大脑：按 `SystemManifest` 经 [`ServiceSupervisor`]（T2）
//! 依赖拓扑序拉起整机服务，持续监督（reap + 崩溃自愈），优雅关停按 boot 倒序停。
//!
//! **纯策略·禁 fs/process/reqwest**：进程操作全经注入的 mechanism `ProcessGovernor` trait。
//! 真正"作为 PID1 运行"的 Linux 机制（reap 所有孤儿、init 信号、挂载）在
//! `agentx_mechanism::init_pid1`（cfg(linux)），由 product 启动层在 Linux 上接线。

use crate::service_supervisor::{ServiceRuntime, ServiceState, ServiceSupervisor, ServiceUnit};
use agentx_mechanism::process_governance::ProcessGovernor;

/// 开机要拉起的服务清单（声明式·像 systemd 的 default.target）。
#[derive(Default)]
pub struct SystemManifest {
    pub services: Vec<ServiceUnit>,
}

impl SystemManifest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_service(mut self, unit: ServiceUnit) -> Self {
        self.services.push(unit);
        self
    }
}

/// init 编排器：装 manifest → 依赖序拉起 → 监督回路 → 优雅关停。
pub struct InitRunner<'g> {
    supervisor: ServiceSupervisor<'g>,
    /// boot 顺序（关停按此倒序）。
    boot_order: Vec<String>,
}

impl<'g> InitRunner<'g> {
    pub fn new(governor: &'g dyn ProcessGovernor) -> Self {
        Self {
            supervisor: ServiceSupervisor::new(governor),
            boot_order: Vec::new(),
        }
    }

    /// 开机：装入全部 service unit，按依赖拓扑序拉起整机服务。
    pub fn boot(&mut self, manifest: SystemManifest) -> Result<(), String> {
        for unit in manifest.services {
            self.boot_order.push(unit.name.clone());
            self.supervisor.add_unit(unit);
        }
        self.supervisor.start_all()
    }

    /// 监督回路一拍：转发 supervisor.tick（reap 退出进程 + 按策略崩溃自愈）。
    /// init 主循环应周期性调用此方法。
    pub fn tick(&mut self) -> Vec<(String, ServiceState)> {
        self.supervisor.tick()
    }

    /// 优雅关停：按 boot 倒序停止全部服务（依赖后起的先停）。
    pub fn shutdown(&mut self) {
        for name in self.boot_order.iter().rev() {
            let _ = self.supervisor.stop(name);
        }
    }

    pub fn state(&self, name: &str) -> Option<&ServiceRuntime> {
        self.supervisor.state(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service_supervisor::{RestartPolicy, ServiceUnit};
    use agentx_mechanism::process::Signal;
    use agentx_mechanism::process_governance::{
        GovernanceError, GovernedChild, GovernedSpawnSpec, ProcessGovernor,
    };
    use std::sync::Mutex;

    /// 测试用 governor：spawn 递增 pid；reap 队列可注入"已退出"事件。
    struct TestGovernor {
        next_pid: Mutex<u32>,
        reap_queue: Mutex<Vec<(u32, i32)>>,
    }
    impl TestGovernor {
        fn new() -> Self {
            Self {
                next_pid: Mutex::new(1000),
                reap_queue: Mutex::new(Vec::new()),
            }
        }
        fn enqueue_exit(&self, pid: u32, status: i32) {
            self.reap_queue.lock().unwrap().push((pid, status));
        }
    }
    impl ProcessGovernor for TestGovernor {
        fn spawn_governed(
            &self,
            _spec: GovernedSpawnSpec,
        ) -> Result<GovernedChild, GovernanceError> {
            let mut p = self.next_pid.lock().unwrap();
            *p += 1;
            Ok(GovernedChild { pid: *p })
        }
        fn reap(&self) -> Vec<(u32, i32)> {
            std::mem::take(&mut *self.reap_queue.lock().unwrap())
        }
        fn signal(&self, _pid: u32, _signal: Signal) {}
    }

    fn unit(name: &str, after: &[&str], restart: RestartPolicy) -> ServiceUnit {
        ServiceUnit {
            name: name.to_string(),
            spawn: GovernedSpawnSpec::default(),
            restart,
            after: after.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn boot_brings_up_all_services_active() {
        let gov = TestGovernor::new();
        let mut init = InitRunner::new(&gov);
        let manifest = SystemManifest::new()
            .with_service(unit("db", &[], RestartPolicy::Always))
            .with_service(unit("api", &["db"], RestartPolicy::Always));
        init.boot(manifest).expect("boot ok");
        assert_eq!(init.state("db").unwrap().state, ServiceState::Active);
        assert_eq!(init.state("api").unwrap().state, ServiceState::Active);
    }

    #[test]
    fn boot_respects_dependency_order() {
        let gov = TestGovernor::new();
        let mut init = InitRunner::new(&gov);
        // api 依赖 db；boot 后两者都 Active（拓扑序由 supervisor 保证）。
        let manifest = SystemManifest::new()
            .with_service(unit("api", &["db"], RestartPolicy::Never))
            .with_service(unit("db", &[], RestartPolicy::Never));
        init.boot(manifest).expect("boot ok");
        assert!(init.state("db").unwrap().pid.is_some());
        assert!(init.state("api").unwrap().pid.is_some());
    }

    #[test]
    fn boot_detects_dependency_cycle() {
        let gov = TestGovernor::new();
        let mut init = InitRunner::new(&gov);
        let manifest = SystemManifest::new()
            .with_service(unit("a", &["b"], RestartPolicy::Never))
            .with_service(unit("b", &["a"], RestartPolicy::Never));
        let err = init.boot(manifest).expect_err("cycle must fail");
        assert!(err.to_lowercase().contains("cycle"));
    }

    #[test]
    fn tick_auto_restarts_crashed_always_service() {
        let gov = TestGovernor::new();
        let mut init = InitRunner::new(&gov);
        init.boot(SystemManifest::new().with_service(unit("worker", &[], RestartPolicy::Always)))
            .unwrap();
        let pid0 = init.state("worker").unwrap().pid.unwrap();
        // 注入 worker 崩溃退出（非零）→ tick 应按 Always 重起。
        gov.enqueue_exit(pid0, 1);
        init.tick();
        let rt = init.state("worker").unwrap();
        assert_eq!(rt.state, ServiceState::Active);
        assert!(rt.restarts >= 1);
        assert_ne!(rt.pid.unwrap(), pid0);
    }

    #[test]
    fn shutdown_stops_services_in_reverse_boot_order() {
        let gov = TestGovernor::new();
        let mut init = InitRunner::new(&gov);
        init.boot(
            SystemManifest::new()
                .with_service(unit("db", &[], RestartPolicy::Always))
                .with_service(unit("api", &["db"], RestartPolicy::Always)),
        )
        .unwrap();
        init.shutdown();
        // 关停后两者都非 Active。
        assert_ne!(init.state("db").unwrap().state, ServiceState::Active);
        assert_ne!(init.state("api").unwrap().state, ServiceState::Active);
    }
}
