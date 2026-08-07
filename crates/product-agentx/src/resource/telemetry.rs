//! P0：只读遥测 — PSI / cgroup stat / 摘要。

use crate::resource::cgroup_fs::CgroupBackend;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PsiSnapshot {
    pub cpu_some_avg10: Option<f64>,
    pub cpu_full_avg10: Option<f64>,
    pub mem_some_avg10: Option<f64>,
    pub mem_full_avg10: Option<f64>,
    pub io_some_avg10: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TierUsage {
    pub name: String,
    pub cpu_usage_usec: Option<u64>,
    pub memory_current: Option<u64>,
    pub memory_events_oom: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub ts: String,
    pub trigger: String,
    pub psi: PsiSnapshot,
    pub tiers: Vec<TierUsage>,
    pub gpu_summary: String,
    pub note: String,
}

/// 解析 `/proc/pressure/*` 单行格式：
/// `some avg10=0.00 avg60=0.00 avg300=0.00 total=0`
pub fn parse_psi_line(line: &str) -> Option<f64> {
    for part in line.split_whitespace() {
        if let Some(v) = part.strip_prefix("avg10=") {
            return v.parse().ok();
        }
    }
    None
}

/// 解析整段 PSI 文件，取 `some` 与 `full` 的 avg10。
pub fn parse_psi_file(content: &str) -> (Option<f64>, Option<f64>) {
    let mut some = None;
    let mut full = None;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with("some ") {
            some = parse_psi_line(line);
        } else if line.starts_with("full ") {
            full = parse_psi_line(line);
        }
    }
    (some, full)
}

/// 解析 `cpu.stat` 中 `usage_usec N`。
pub fn parse_cpu_stat_usage_usec(content: &str) -> Option<u64> {
    for line in content.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("usage_usec") {
            return it.next()?.parse().ok();
        }
    }
    None
}

/// 解析 `memory.events`：优先 `oom_kill`，否则回退 `oom`。
pub fn parse_memory_events_oom_kill(content: &str) -> Option<u64> {
    let mut oom = None;
    let mut oom_kill = None;
    for line in content.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("oom_kill") => {
                oom_kill = it.next().and_then(|s| s.parse().ok());
            }
            Some("oom") => {
                oom = it.next().and_then(|s| s.parse().ok());
            }
            _ => {}
        }
    }
    oom_kill.or(oom)
}

pub fn collect_telemetry(backend: &dyn CgroupBackend, _storage: &Path) -> TelemetrySnapshot {
    let psi = backend.read_psi();
    let mut tiers = Vec::new();
    for name in ["interactive", "agent-task", "background"] {
        tiers.push(TierUsage {
            name: name.into(),
            cpu_usage_usec: backend.read_cpu_usage_usec(name),
            memory_current: backend.read_memory_current(name),
            memory_events_oom: backend.read_memory_oom_kill(name),
        });
    }
    TelemetrySnapshot {
        ts: chrono::Utc::now().to_rfc3339(),
        trigger: String::new(),
        psi,
        tiers,
        gpu_summary: String::new(),
        note: "p0-readonly".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_psi_sample() {
        let sample = "some avg10=12.34 avg60=1.00 avg300=0.10 total=999\nfull avg10=0.50 avg60=0.00 avg300=0.00 total=1\n";
        let (s, f) = parse_psi_file(sample);
        assert_eq!(s, Some(12.34));
        assert_eq!(f, Some(0.50));
    }

    #[test]
    fn parse_cpu_stat() {
        let s = "usage_usec 12345\nuser_usec 100\n";
        assert_eq!(parse_cpu_stat_usage_usec(s), Some(12345));
    }

    #[test]
    fn parse_oom_events() {
        let s = "low 0\noom 2\noom_kill 1\n";
        assert_eq!(parse_memory_events_oom_kill(s), Some(1));
    }
}
