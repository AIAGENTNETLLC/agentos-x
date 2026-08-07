//! GPU L1 账本 + L2 软公平（预算超限 → frame drop 请求）。

use crate::resource::cgroup_fs::CgroupBackend;
use crate::resource::policy::ResourcePolicy;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GpuLedger {
    pub window_secs: u64,
    pub per_pid: BTreeMap<String, u64>,
    pub total: u64,
}

impl GpuLedger {
    pub fn summary_line(&self) -> String {
        format!(
            "pids={} total_cycles={} window_secs={}",
            self.per_pid.len(),
            self.total,
            self.window_secs
        )
    }
}

#[derive(Debug, Clone)]
pub struct GpuAction {
    pub target: String,
    pub knob: String,
    pub from: String,
    pub to: String,
    pub reason: String,
}

pub fn build_gpu_ledger(backend: &dyn CgroupBackend, window_secs: u64) -> GpuLedger {
    let map = backend.scan_gpu_fdinfo();
    let mut per_pid = BTreeMap::new();
    let mut total = 0u64;
    for (pid, v) in map {
        total = total.saturating_add(v);
        per_pid.insert(pid.to_string(), v);
    }
    GpuLedger {
        window_secs,
        per_pid,
        total,
    }
}

/// L2：单 pid 占比 > budget% → request_frame_drop。
pub fn apply_gpu_soft_fairness(
    backend: &dyn CgroupBackend,
    policy: &ResourcePolicy,
    ledger: &GpuLedger,
    trigger: &str,
) -> Vec<GpuAction> {
    let mut out = Vec::new();
    if ledger.total == 0 {
        return out;
    }
    let budget = policy.gpu.app_budget_pct_per_sec as u64;
    for (pid_s, cycles) in &ledger.per_pid {
        let pct = (*cycles).saturating_mul(100) / ledger.total.max(1);
        if pct > budget {
            let pid: u32 = pid_s.parse().unwrap_or(0);
            let reason = format!(
                "gpu budget {budget}% exceeded pid={pid_s} pct={pct} trigger={trigger}"
            );
            let _ = backend.request_frame_drop(pid, &reason);
            out.push(GpuAction {
                target: format!("pid:{pid_s}"),
                knob: "frame_drop".into(),
                from: format!("{pct}%"),
                to: format!("≤{budget}%"),
                reason,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::cgroup_fs::FakeCgroupBackend;

    #[test]
    fn ledger_and_soft_fairness() {
        let mut backend = FakeCgroupBackend::with_defaults();
        {
            let mut g = backend.gpu.lock().unwrap();
            g.insert(100, 80);
            g.insert(200, 20);
        }
        let policy = ResourcePolicy::default();
        let ledger = build_gpu_ledger(&backend, 60);
        assert_eq!(ledger.total, 100);
        let acts = apply_gpu_soft_fairness(&backend, &policy, &ledger, "tick");
        assert!(acts.iter().any(|a| a.target == "pid:100"));
        let drops = backend.frame_drops.lock().unwrap();
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].0, 100);
    }
}
