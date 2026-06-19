//! OS 化服务治理层：SystemD 雏形。
//!
//! 纯策略灵魂层：状态机 / 依赖拓扑排序 / 重启退避计数 / 崩溃自愈。
//! 进程操作全部经注入的 [`ProcessGovernor`] trait，soul 不碰 fs / process / reqwest。

use agentx_mechanism::process_governance::{
    GovernedChild, GovernedSpawnSpec, GovernanceError, ProcessGovernor,
};
use agentx_mechanism::process::Signal;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

// ─── 公开类型 ─────────────────────────────────────────────────────────────────────

/// 服务重启策略。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartPolicy {
    /// 退出后从不重启。
    Never,
    /// 退出码非 0（失败）时重启，最多 `max_retries` 次。
    OnFailure { max_retries: u32 },
    /// 无论退出码始终重启（无上限）。
    Always,
}

/// 服务当前状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceState {
    /// 未启动。
    Inactive,
    /// 正在启动（spawn 已发出、等待 Active 确认）。
    Starting,
    /// 运行中。
    Active,
    /// 已失败（超出重试次数或 Never 策略退出）。
    Failed,
    /// 正在停止（已发 TERM 信号、等待收割）。
    Stopping,
}

/// 服务单元定义。
#[derive(Debug, Clone)]
pub struct ServiceUnit {
    pub name: String,
    /// 进程规格（含可选 cgroup 限额 / sandbox）。
    pub spawn: GovernedSpawnSpec,
    pub restart: RestartPolicy,
    /// 依赖的服务名（需先起，拓扑排序依据）。
    pub after: Vec<String>,
}

/// 单个服务的运行时状态快照。
#[derive(Debug, Clone)]
pub struct ServiceRuntime {
    pub state: ServiceState,
    pub pid: Option<u32>,
    pub restarts: u32,
}

/// 服务治理监督器。
///
/// 持有注入的 [`ProcessGovernor`] 引用；自身纯逻辑，不碰任何 OS 资源。
pub struct ServiceSupervisor<'g> {
    governor: &'g dyn ProcessGovernor,
    units: BTreeMap<String, ServiceUnit>,
    runtimes: BTreeMap<String, ServiceRuntime>,
}

impl<'g> ServiceSupervisor<'g> {
    /// 以给定 governor 构造监督器。
    pub fn new(governor: &'g dyn ProcessGovernor) -> Self {
        Self {
            governor,
            units: BTreeMap::new(),
            runtimes: BTreeMap::new(),
        }
    }

    /// 注册服务单元（幂等：同名覆盖）。
    pub fn add_unit(&mut self, unit: ServiceUnit) {
        let name = unit.name.clone();
        self.runtimes.entry(name.clone()).or_insert(ServiceRuntime {
            state: ServiceState::Inactive,
            pid: None,
            restarts: 0,
        });
        self.units.insert(name, unit);
    }

    /// 启动指定服务（递归先起 `after` 依赖，拓扑序，环检测）。
    ///
    /// 返回错误：依赖环、依赖不存在、governor spawn 失败。
    pub fn start(&mut self, name: &str) -> Result<(), String> {
        // 先做全局依赖拓扑排序（含环检测），按序启动。
        let order = self.topo_order_for(name)?;
        for svc in &order {
            self.start_single(svc)?;
        }
        Ok(())
    }

    /// 停止指定服务：发 TERM 信号，置 Stopping → Inactive。
    pub fn stop(&mut self, name: &str) -> Result<(), String> {
        let rt = self
            .runtimes
            .get_mut(name)
            .ok_or_else(|| format!("unknown service: {}", name))?;
        if let Some(pid) = rt.pid {
            self.governor.signal(pid, Signal::Term);
        }
        rt.state = ServiceState::Stopping;
        rt.pid = None;
        rt.state = ServiceState::Inactive;
        Ok(())
    }

    /// 监督回路：调用 governor.reap() 收割退出子进程，按 RestartPolicy 决策。
    ///
    /// 返回状态发生变更的 `(service_name, new_state)` 列表。
    pub fn tick(&mut self) -> Vec<(String, ServiceState)> {
        let reaped = self.governor.reap();
        if reaped.is_empty() {
            return vec![];
        }

        // 建立 pid → service_name 索引。
        let pid_map: HashMap<u32, String> = self
            .runtimes
            .iter()
            .filter_map(|(name, rt)| rt.pid.map(|pid| (pid, name.clone())))
            .collect();

        let mut changes = Vec::new();
        for (pid, exit_code) in reaped {
            let Some(svc_name) = pid_map.get(&pid) else {
                continue;
            };
            let Some(unit) = self.units.get(svc_name).cloned() else {
                continue;
            };
            let Some(rt) = self.runtimes.get_mut(svc_name.as_str()) else {
                continue;
            };

            // 只关心 Active 态退出（Stopping 不重启）。
            if rt.state == ServiceState::Stopping || rt.state == ServiceState::Inactive {
                rt.pid = None;
                continue;
            }

            rt.pid = None;
            let failed = exit_code != 0;

            let new_state = match &unit.restart {
                RestartPolicy::Never => ServiceState::Failed,
                RestartPolicy::OnFailure { max_retries } => {
                    if !failed {
                        // 正常退出不重起
                        ServiceState::Inactive
                    } else if rt.restarts >= *max_retries {
                        ServiceState::Failed
                    } else {
                        rt.restarts += 1;
                        match self.governor.spawn_governed(unit.spawn.clone()) {
                            Ok(GovernedChild { pid }) => {
                                rt.pid = Some(pid);
                                ServiceState::Active
                            }
                            Err(_) => ServiceState::Failed,
                        }
                    }
                }
                RestartPolicy::Always => {
                    rt.restarts += 1;
                    match self.governor.spawn_governed(unit.spawn.clone()) {
                        Ok(GovernedChild { pid }) => {
                            rt.pid = Some(pid);
                            ServiceState::Active
                        }
                        Err(_) => ServiceState::Failed,
                    }
                }
            };

            rt.state = new_state.clone();
            changes.push((svc_name.clone(), new_state));
        }
        changes
    }

    /// 查询服务运行时状态。
    pub fn state(&self, name: &str) -> Option<&ServiceRuntime> {
        self.runtimes.get(name)
    }

    /// 按依赖拓扑顺序启动所有已注册服务。
    pub fn start_all(&mut self) -> Result<(), String> {
        let order = self.full_topo_order()?;
        for name in order {
            self.start_single(&name)?;
        }
        Ok(())
    }

    // ─── 私有辅助 ──────────────────────────────────────────────────────────────────

    /// 启动单个服务（不递归依赖，外层已保证依赖先起）。
    fn start_single(&mut self, name: &str) -> Result<(), String> {
        let rt = self
            .runtimes
            .get(name)
            .ok_or_else(|| format!("unknown service: {}", name))?;

        // 已经在运行，跳过。
        if rt.state == ServiceState::Active || rt.state == ServiceState::Starting {
            return Ok(());
        }

        let spawn_spec = self
            .units
            .get(name)
            .ok_or_else(|| format!("no unit for: {}", name))?
            .spawn
            .clone();

        let rt = self.runtimes.get_mut(name).unwrap();
        rt.state = ServiceState::Starting;

        match self.governor.spawn_governed(spawn_spec) {
            Ok(GovernedChild { pid }) => {
                rt.pid = Some(pid);
                rt.state = ServiceState::Active;
                Ok(())
            }
            Err(GovernanceError::Unsupported) => {
                // macOS 测试桩：没有真实进程，但在测试中可通过 SpawnInterceptor 覆盖。
                // 对 StubProcessGovernor（测试外），允许 Unsupported 转为 Failed 不报错，
                // 方便纯策略层单元测试验证状态机。
                rt.state = ServiceState::Failed;
                Err(format!("spawn unsupported for service: {}", name))
            }
            Err(GovernanceError::Failed(msg)) => {
                rt.state = ServiceState::Failed;
                Err(format!("spawn failed for {}: {}", name, msg))
            }
        }
    }

    /// 针对单个目标服务，DFS 构建其依赖链的拓扑序（含环检测）。
    fn topo_order_for(&self, target: &str) -> Result<Vec<String>, String> {
        if !self.units.contains_key(target) {
            return Err(format!("unknown service: {}", target));
        }
        let mut order = Vec::new();
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        self.dfs_visit(target, &mut visiting, &mut visited, &mut order)?;
        Ok(order)
    }

    /// 全量拓扑排序（start_all 用）。
    fn full_topo_order(&self) -> Result<Vec<String>, String> {
        // Kahn's BFS：计算入度，按 BTreeMap 保证确定性顺序。
        let names: Vec<String> = self.units.keys().cloned().collect();
        let mut in_degree: BTreeMap<String, usize> = names.iter().map(|n| (n.clone(), 0)).collect();
        let mut adj: BTreeMap<String, Vec<String>> = names.iter().map(|n| (n.clone(), vec![])).collect();

        for unit in self.units.values() {
            for dep in &unit.after {
                if !self.units.contains_key(dep.as_str()) {
                    return Err(format!("unknown dependency '{}' in unit '{}'", dep, unit.name));
                }
                // dep → unit.name（dep 先，unit.name 后）
                adj.get_mut(dep).unwrap().push(unit.name.clone());
                *in_degree.get_mut(&unit.name).unwrap() += 1;
            }
        }

        let mut queue: VecDeque<String> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(n, _)| n.clone())
            .collect();
        let mut result = Vec::new();

        while let Some(node) = queue.pop_front() {
            result.push(node.clone());
            if let Some(successors) = adj.get(&node) {
                for s in successors {
                    let deg = in_degree.get_mut(s).unwrap();
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(s.clone());
                    }
                }
            }
        }

        if result.len() != names.len() {
            return Err("dependency cycle detected in service units".to_string());
        }
        Ok(result)
    }

    /// DFS 拓扑访问（Tarjan 风格）。`visiting` = 当前路径上（环检测）。
    fn dfs_visit(
        &self,
        name: &str,
        visiting: &mut HashSet<String>,
        visited: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) -> Result<(), String> {
        if visited.contains(name) {
            return Ok(());
        }
        if !visiting.insert(name.to_string()) {
            return Err(format!("dependency cycle detected involving service '{}'", name));
        }
        if let Some(unit) = self.units.get(name) {
            for dep in &unit.after {
                if !self.units.contains_key(dep.as_str()) {
                    return Err(format!("unknown dependency '{}' in service '{}'", dep, name));
                }
                self.dfs_visit(dep, visiting, visited, order)?;
            }
        }
        visiting.remove(name);
        visited.insert(name.to_string());
        order.push(name.to_string());
        Ok(())
    }
}

// ─── 单元测试 ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use agentx_mechanism::process_governance::{
        GovernedChild, GovernedSpawnSpec, GovernanceError, ProcessGovernor,
    };
    use agentx_mechanism::process::Signal;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    // ─── 可控测试用 governor ──────────────────────────────────────────────────────

    /// 可编程测试 governor：可配置 spawn 是否成功，记录信号，手动推入 reaped 列表。
    struct MockGovernor {
        spawn_ok: bool,
        next_pid: Arc<Mutex<u32>>,
        reaped: Arc<Mutex<Vec<(u32, i32)>>>,
        signals: Arc<Mutex<Vec<(u32, Signal)>>>,
    }

    impl MockGovernor {
        fn new_ok() -> Self {
            Self {
                spawn_ok: true,
                next_pid: Arc::new(Mutex::new(1000)),
                reaped: Arc::new(Mutex::new(vec![])),
                signals: Arc::new(Mutex::new(vec![])),
            }
        }

        fn new_fail() -> Self {
            Self {
                spawn_ok: false,
                next_pid: Arc::new(Mutex::new(1000)),
                reaped: Arc::new(Mutex::new(vec![])),
                signals: Arc::new(Mutex::new(vec![])),
            }
        }

        fn push_exit(&self, pid: u32, code: i32) {
            self.reaped.lock().unwrap().push((pid, code));
        }
    }

    impl ProcessGovernor for MockGovernor {
        fn spawn_governed(&self, _spec: GovernedSpawnSpec) -> Result<GovernedChild, GovernanceError> {
            if self.spawn_ok {
                let mut pid = self.next_pid.lock().unwrap();
                let p = *pid;
                *pid += 1;
                Ok(GovernedChild { pid: p })
            } else {
                Err(GovernanceError::Failed("mock spawn fail".into()))
            }
        }

        fn reap(&self) -> Vec<(u32, i32)> {
            let mut v = self.reaped.lock().unwrap();
            let out = v.clone();
            v.clear();
            out
        }

        fn signal(&self, pid: u32, signal: Signal) {
            self.signals.lock().unwrap().push((pid, signal));
        }
    }

    fn make_unit(name: &str, restart: RestartPolicy, after: Vec<&str>) -> ServiceUnit {
        ServiceUnit {
            name: name.to_string(),
            spawn: GovernedSpawnSpec::default(),
            restart,
            after: after.into_iter().map(|s| s.to_string()).collect(),
        }
    }

    // ─── 测试 1: 起服务 → Active ────────────────────────────────────────────────

    #[test]
    fn start_sets_active() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("alpha", RestartPolicy::Never, vec![]));
        sup.start("alpha").unwrap();
        let rt = sup.state("alpha").unwrap();
        assert_eq!(rt.state, ServiceState::Active);
        assert!(rt.pid.is_some());
    }

    // ─── 测试 2: 依赖先起（start 递归 after）────────────────────────────────────

    #[test]
    fn start_respects_after_ordering() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("base", RestartPolicy::Never, vec![]));
        sup.add_unit(make_unit("app", RestartPolicy::Never, vec!["base"]));

        sup.start("app").unwrap();

        assert_eq!(sup.state("base").unwrap().state, ServiceState::Active);
        assert_eq!(sup.state("app").unwrap().state, ServiceState::Active);
        // base 先起，pid 更小
        let base_pid = sup.state("base").unwrap().pid.unwrap();
        let app_pid = sup.state("app").unwrap().pid.unwrap();
        assert!(base_pid < app_pid, "base must start before app");
    }

    // ─── 测试 3: stop → Inactive ────────────────────────────────────────────────

    #[test]
    fn stop_sets_inactive() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("svc", RestartPolicy::Never, vec![]));
        sup.start("svc").unwrap();
        assert_eq!(sup.state("svc").unwrap().state, ServiceState::Active);
        sup.stop("svc").unwrap();
        assert_eq!(sup.state("svc").unwrap().state, ServiceState::Inactive);
        assert!(sup.state("svc").unwrap().pid.is_none());
    }

    // ─── 测试 4: tick 收割退出 + Never → Failed ─────────────────────────────────

    #[test]
    fn tick_reap_never_policy_failed() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("svc", RestartPolicy::Never, vec![]));
        sup.start("svc").unwrap();
        let pid = sup.state("svc").unwrap().pid.unwrap();

        g.push_exit(pid, 1); // 异常退出
        let changes = sup.tick();
        assert!(changes.iter().any(|(n, s)| n == "svc" && *s == ServiceState::Failed));
        assert_eq!(sup.state("svc").unwrap().state, ServiceState::Failed);
    }

    // ─── 测试 5: tick + OnFailure 在 max_retries 内重起 ─────────────────────────

    #[test]
    fn tick_on_failure_restarts_within_max() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit(
            "svc",
            RestartPolicy::OnFailure { max_retries: 3 },
            vec![],
        ));
        sup.start("svc").unwrap();

        for i in 0..3 {
            let pid = sup.state("svc").unwrap().pid.unwrap();
            g.push_exit(pid, 1);
            let changes = sup.tick();
            assert!(
                changes.iter().any(|(n, s)| n == "svc" && *s == ServiceState::Active),
                "retry {} should restart to Active", i
            );
        }
        assert_eq!(sup.state("svc").unwrap().restarts, 3);
    }

    // ─── 测试 6: OnFailure 超 max_retries → Failed ──────────────────────────────

    #[test]
    fn tick_on_failure_exceeds_max_retries_failed() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit(
            "svc",
            RestartPolicy::OnFailure { max_retries: 2 },
            vec![],
        ));
        sup.start("svc").unwrap();

        // 消耗 2 次重试
        for _ in 0..2 {
            let pid = sup.state("svc").unwrap().pid.unwrap();
            g.push_exit(pid, 1);
            sup.tick();
        }
        // 第 3 次崩溃 → 超限 → Failed
        let pid = sup.state("svc").unwrap().pid.unwrap();
        g.push_exit(pid, 1);
        let changes = sup.tick();
        assert!(changes.iter().any(|(n, s)| n == "svc" && *s == ServiceState::Failed));
        assert_eq!(sup.state("svc").unwrap().state, ServiceState::Failed);
    }

    // ─── 测试 7: Always 策略无限重起 ────────────────────────────────────────────

    #[test]
    fn tick_always_restarts_indefinitely() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("svc", RestartPolicy::Always, vec![]));
        sup.start("svc").unwrap();

        for round in 0..5 {
            let pid = sup.state("svc").unwrap().pid.unwrap();
            g.push_exit(pid, 1);
            let changes = sup.tick();
            assert!(
                changes.iter().any(|(n, s)| n == "svc" && *s == ServiceState::Active),
                "round {} should restart", round
            );
        }
        assert_eq!(sup.state("svc").unwrap().restarts, 5);
    }

    // ─── 测试 8: 依赖环检测 ─────────────────────────────────────────────────────

    #[test]
    fn cycle_detection_returns_error() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("a", RestartPolicy::Never, vec!["b"]));
        sup.add_unit(make_unit("b", RestartPolicy::Never, vec!["c"]));
        sup.add_unit(make_unit("c", RestartPolicy::Never, vec!["a"])); // 环
        let result = sup.start("a");
        assert!(result.is_err(), "cycle should return error");
        assert!(result.unwrap_err().contains("cycle"));
    }

    // ─── 测试 9: start_all 按拓扑序全起 ─────────────────────────────────────────

    #[test]
    fn start_all_starts_all_services_in_order() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("db", RestartPolicy::Never, vec![]));
        sup.add_unit(make_unit("cache", RestartPolicy::Never, vec![]));
        sup.add_unit(make_unit("api", RestartPolicy::Never, vec!["db", "cache"]));
        sup.start_all().unwrap();
        assert_eq!(sup.state("db").unwrap().state, ServiceState::Active);
        assert_eq!(sup.state("cache").unwrap().state, ServiceState::Active);
        assert_eq!(sup.state("api").unwrap().state, ServiceState::Active);
        // api.pid > db.pid 且 api.pid > cache.pid（后起）
        let db_pid = sup.state("db").unwrap().pid.unwrap();
        let cache_pid = sup.state("cache").unwrap().pid.unwrap();
        let api_pid = sup.state("api").unwrap().pid.unwrap();
        assert!(api_pid > db_pid);
        assert!(api_pid > cache_pid);
    }

    // ─── 测试 10: OnFailure 正常退出（exit 0）不重启 ─────────────────────────────

    #[test]
    fn on_failure_normal_exit_no_restart() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit(
            "svc",
            RestartPolicy::OnFailure { max_retries: 5 },
            vec![],
        ));
        sup.start("svc").unwrap();
        let pid = sup.state("svc").unwrap().pid.unwrap();
        g.push_exit(pid, 0); // 正常退出
        let changes = sup.tick();
        assert!(changes.iter().any(|(n, s)| n == "svc" && *s == ServiceState::Inactive));
        assert_eq!(sup.state("svc").unwrap().state, ServiceState::Inactive);
    }

    // ─── 测试 11: 未知服务名返回错误 ─────────────────────────────────────────────

    #[test]
    fn start_unknown_service_returns_error() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        assert!(sup.start("nonexistent").is_err());
        assert!(sup.stop("nonexistent").is_err());
    }

    // ─── 测试 12: 已 Active 服务 start 幂等 ──────────────────────────────────────

    #[test]
    fn start_idempotent_for_active_service() {
        let g = MockGovernor::new_ok();
        let mut sup = ServiceSupervisor::new(&g);
        sup.add_unit(make_unit("svc", RestartPolicy::Never, vec![]));
        sup.start("svc").unwrap();
        let pid1 = sup.state("svc").unwrap().pid.unwrap();
        sup.start("svc").unwrap(); // 第二次 start
        let pid2 = sup.state("svc").unwrap().pid.unwrap();
        assert_eq!(pid1, pid2, "已 Active 服务不应重复 spawn");
    }
}
