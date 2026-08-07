//! agent 全局资源调度子系统（CPU / 内存 / GPU）
//!
//! 真源：`delivery/DEVPLAN_agent全局资源调度_CPU内存GPU_2026-08-07.md`
//! 阶段：P0 遥测 → P1 cgroup 编排 → P2 策略闭环 → P3 GPU L1–L2
//!
//! kill-switch（env，缺省 = on for manager when unset for P0 read path only when enabled explicitly）:
//! - `AGENTX_RESOURCE_MANAGER=off` 总闸
//! - `AGENTX_RESOURCE_CPU=off` / `_MEM=off` / `_GPU=off` 分闸
//!
//! 默认：**manager 未显式 off 时允许 P0 遥测**；写 cgroup 须 manager 开且分闸开。
//! fail-open：写失败 / daemon 死 → 系统回内核默认。

pub mod audit;
pub mod cgroup_fs;
pub mod classify;
pub mod cpu;
pub mod gpu;
pub mod mem;
pub mod policy;
pub mod telemetry;

use crate::resource::audit::{append_decision, write_telemetry_snapshot, DecisionRecord};
use crate::resource::cgroup_fs::{CgroupBackend, LiveCgroupBackend};
use crate::resource::classify::{classify_process, ProcessInfo, Tier};
use crate::resource::cpu::{apply_cpu_policy, CpuDecision};
use crate::resource::gpu::{apply_gpu_soft_fairness, build_gpu_ledger, GpuAction};
use crate::resource::mem::{apply_mem_policy, MemDecision};
use crate::resource::policy::{load_policy, ResourcePolicy};
use crate::resource::telemetry::{collect_telemetry, PsiSnapshot, TelemetrySnapshot};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 相对 AGENTX_HOME 的策略表路径。
pub const POLICY_REL: &str = "resource_policy.json";
/// 兼容烤盘路径：`/opt/agentx/resource_policy.json` 与 storage 根同布局时即此相对名。
pub const TELEMETRY_EVIDENCE_REL: &str = "evidence/resource_telemetry.json";
pub const DECISIONS_EVIDENCE_REL: &str = "evidence/resource_decisions.jsonl";
pub const GPU_LEDGER_REL: &str = "evidence/gpu_ledger.json";
/// 焦点 owner pid 桩（测试 / 合成器旁路写入）。
pub const FOCUS_PID_REL: &str = "resource/focus_owner_pid";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillSwitches {
    pub manager: bool,
    pub cpu: bool,
    pub mem: bool,
    pub gpu: bool,
}

impl KillSwitches {
    /// 从环境变量读取。`AGENTX_RESOURCE_MANAGER=off` 关闭一切。
    pub fn from_env() -> Self {
        Self {
            manager: env_flag_on("AGENTX_RESOURCE_MANAGER"),
            cpu: env_flag_on("AGENTX_RESOURCE_CPU"),
            mem: env_flag_on("AGENTX_RESOURCE_MEM"),
            gpu: env_flag_on("AGENTX_RESOURCE_GPU"),
        }
    }
}

/// `off`/`0`/`false` → false；缺省或其它 → true（fail-open 可关，默认允许）。
fn env_flag_on(key: &str) -> bool {
    match std::env::var(key) {
        Ok(v) => {
            let t = v.trim().to_ascii_lowercase();
            !(t == "off" || t == "0" || t == "false" || t == "no")
        }
        Err(_) => true,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceTickReport {
    pub ts: String,
    pub manager_enabled: bool,
    pub telemetry_written: bool,
    pub decisions: usize,
    pub trigger: String,
    pub psi_cpu_some_avg10: Option<f64>,
    pub psi_mem_some_avg10: Option<f64>,
}

/// 状态机（防抖动）：连续解除压力拍数。
#[derive(Debug, Default, Clone)]
pub struct ResourceState {
    pub calm_cpu_ticks: u32,
    pub calm_mem_ticks: u32,
    pub last_cpu_step: i32,
    pub last_mem_step: i32,
    pub weight_callbacks_this_hour: u32,
    pub hour_bucket: i64,
}

/// 单拍决策入口（纯编排；I/O 经 `CgroupBackend` + 路径）。
pub fn tick_once(
    storage: &Path,
    switches: KillSwitches,
    backend: &dyn CgroupBackend,
    state: &mut ResourceState,
    trigger: &str,
    focus_pid: Option<u32>,
    processes: &[ProcessInfo],
    total_ram_bytes: u64,
) -> ResourceTickReport {
    let ts = Utc::now().to_rfc3339();
    if !switches.manager {
        return ResourceTickReport {
            ts,
            manager_enabled: false,
            telemetry_written: false,
            decisions: 0,
            trigger: trigger.into(),
            psi_cpu_some_avg10: None,
            psi_mem_some_avg10: None,
        };
    }

    let policy = load_policy(storage);
    let mut tele = collect_telemetry(backend, storage);
    tele.trigger = trigger.to_string();

    // P3 L1: GPU ledger always part of telemetry when manager on
    let ledger = build_gpu_ledger(backend, policy.gpu.ledger_window_secs);
    tele.gpu_summary = ledger.summary_line();
    let _ = write_json_atomic(&storage.join(GPU_LEDGER_REL), &ledger);

    let tele_ok = write_telemetry_snapshot(storage, &tele).is_ok();

    let mut decisions: Vec<DecisionRecord> = Vec::new();

    // classify (P1)
    let mut tiers: Vec<(u32, Tier)> = processes
        .iter()
        .map(|p| {
            let t = classify_process(p, focus_pid, &policy.protected);
            (p.pid, t)
        })
        .collect();
    if tiers.is_empty() {
        // still apply slice-level knobs even without process list
        for tier in [Tier::Interactive, Tier::AgentTask, Tier::Background] {
            tiers.push((0, tier));
        }
    }

    // P1+P2 CPU/MEM when switches allow writes
    if switches.cpu {
        let cpu_ds = apply_cpu_policy(
            backend,
            &policy,
            &tele.psi,
            state,
            trigger,
            focus_pid.is_some(),
        );
        for d in cpu_ds {
            decisions.push(decision_from_cpu(&ts, trigger, d));
        }
    }
    if switches.mem {
        let mem_ds = apply_mem_policy(
            backend,
            &policy,
            &tele.psi,
            state,
            trigger,
            total_ram_bytes,
        );
        for d in mem_ds {
            decisions.push(decision_from_mem(&ts, trigger, d));
        }
    }
    if switches.gpu {
        let gpu_ds = apply_gpu_soft_fairness(backend, &policy, &ledger, trigger);
        for d in gpu_ds {
            decisions.push(decision_from_gpu(&ts, trigger, d));
        }
    }

    for d in &decisions {
        let _ = append_decision(storage, d);
    }

    ResourceTickReport {
        ts,
        manager_enabled: true,
        telemetry_written: tele_ok,
        decisions: decisions.len(),
        trigger: trigger.into(),
        psi_cpu_some_avg10: tele.psi.cpu_some_avg10,
        psi_mem_some_avg10: tele.psi.mem_some_avg10,
    }
}

fn decision_from_cpu(ts: &str, trigger: &str, d: CpuDecision) -> DecisionRecord {
    DecisionRecord {
        ts: ts.into(),
        trigger: trigger.into(),
        target: d.target,
        knob: d.knob,
        from: d.from,
        to: d.to,
        reason: d.reason,
    }
}

fn decision_from_mem(ts: &str, trigger: &str, d: MemDecision) -> DecisionRecord {
    DecisionRecord {
        ts: ts.into(),
        trigger: trigger.into(),
        target: d.target,
        knob: d.knob,
        from: d.from,
        to: d.to,
        reason: d.reason,
    }
}

fn decision_from_gpu(ts: &str, trigger: &str, d: GpuAction) -> DecisionRecord {
    DecisionRecord {
        ts: ts.into(),
        trigger: trigger.into(),
        target: d.target,
        knob: d.knob,
        from: d.from,
        to: d.to,
        reason: d.reason,
    }
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    let body = serde_json::to_vec_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

/// daemon 主循环节流入口：manager off 则零 I/O。
pub fn maybe_run_throttled(storage: &Path) -> Option<ResourceTickReport> {
    let switches = KillSwitches::from_env();
    if !switches.manager {
        return None;
    }
    let backend = LiveCgroupBackend::new();
    let mut state = load_state(storage);
    let focus = read_focus_pid(storage);
    let procs = backend.list_processes();
    let ram = backend.total_ram_bytes();
    let report = tick_once(
        storage,
        switches,
        &backend,
        &mut state,
        "tick",
        focus,
        &procs,
        ram,
    );
    let _ = save_state(storage, &state);
    Some(report)
}

fn read_focus_pid(storage: &Path) -> Option<u32> {
    let p = storage.join(FOCUS_PID_REL);
    let s = std::fs::read_to_string(p).ok()?;
    s.trim().parse().ok()
}

fn state_path(storage: &Path) -> PathBuf {
    storage.join("resource/state.json")
}

fn load_state(storage: &Path) -> ResourceState {
    let p = state_path(storage);
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_state(storage: &Path, state: &ResourceState) -> std::io::Result<()> {
    let p = state_path(storage);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // ResourceState is not Serialize by default — use a thin mirror
    #[derive(Serialize, Deserialize)]
    struct S {
        calm_cpu_ticks: u32,
        calm_mem_ticks: u32,
        last_cpu_step: i32,
        last_mem_step: i32,
        weight_callbacks_this_hour: u32,
        hour_bucket: i64,
    }
    let s = S {
        calm_cpu_ticks: state.calm_cpu_ticks,
        calm_mem_ticks: state.calm_mem_ticks,
        last_cpu_step: state.last_cpu_step,
        last_mem_step: state.last_mem_step,
        weight_callbacks_this_hour: state.weight_callbacks_this_hour,
        hour_bucket: state.hour_bucket,
    };
    std::fs::write(p, serde_json::to_vec_pretty(&s).unwrap_or_default())
}

// Deserialize path for load_state
impl<'de> Deserialize<'de> for ResourceState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct S {
            #[serde(default)]
            calm_cpu_ticks: u32,
            #[serde(default)]
            calm_mem_ticks: u32,
            #[serde(default)]
            last_cpu_step: i32,
            #[serde(default)]
            last_mem_step: i32,
            #[serde(default)]
            weight_callbacks_this_hour: u32,
            #[serde(default)]
            hour_bucket: i64,
        }
        let s = S::deserialize(deserializer)?;
        Ok(ResourceState {
            calm_cpu_ticks: s.calm_cpu_ticks,
            calm_mem_ticks: s.calm_mem_ticks,
            last_cpu_step: s.last_cpu_step,
            last_mem_step: s.last_mem_step,
            weight_callbacks_this_hour: s.weight_callbacks_this_hour,
            hour_bucket: s.hour_bucket,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::cgroup_fs::FakeCgroupBackend;
    use std::sync::Mutex;

    #[test]
    fn kill_switch_off_produces_no_telemetry_file() {
        let dir = tempfile_dir("rm-off");
        let switches = KillSwitches {
            manager: false,
            cpu: true,
            mem: true,
            gpu: true,
        };
        let backend = FakeCgroupBackend::with_defaults();
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            switches,
            &backend,
            &mut state,
            "tick",
            None,
            &[],
            8 * 1024 * 1024 * 1024,
        );
        assert!(!r.manager_enabled);
        assert!(!r.telemetry_written);
        assert!(!dir.join(TELEMETRY_EVIDENCE_REL).exists());
        assert!(!dir.join(DECISIONS_EVIDENCE_REL).exists());
    }

    #[test]
    fn manager_on_writes_telemetry_even_when_cpu_mem_gpu_off() {
        let dir = tempfile_dir("rm-p0");
        let switches = KillSwitches {
            manager: true,
            cpu: false,
            mem: false,
            gpu: false,
        };
        let backend = FakeCgroupBackend::with_defaults();
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            switches,
            &backend,
            &mut state,
            "tick",
            None,
            &[],
            8 * 1024 * 1024 * 1024,
        );
        assert!(r.manager_enabled);
        assert!(r.telemetry_written);
        assert_eq!(r.decisions, 0);
        let tele_path = dir.join(TELEMETRY_EVIDENCE_REL);
        assert!(tele_path.exists(), "P0 must write resource_telemetry.json");
        let body = std::fs::read_to_string(&tele_path).unwrap();
        assert!(body.contains("psi") || body.contains("cpu_some"));
    }

    #[test]
    fn p1_cpu_writes_decision_on_high_psi() {
        let dir = tempfile_dir("rm-p1");
        let switches = KillSwitches {
            manager: true,
            cpu: true,
            mem: false,
            gpu: false,
        };
        let mut backend = FakeCgroupBackend::with_defaults();
        backend.psi_cpu_some_avg10 = 45.0; // > 30
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            switches,
            &backend,
            &mut state,
            "psi_cpu",
            None,
            &[],
            8 * 1024 * 1024 * 1024,
        );
        assert!(r.decisions >= 1);
        let dec = std::fs::read_to_string(dir.join(DECISIONS_EVIDENCE_REL)).unwrap();
        assert!(dec.contains("cpu.max") || dec.contains("cpu.weight") || dec.contains("background"));
    }

    fn tempfile_dir(tag: &str) -> PathBuf {
        // process-unique under target-like tmp inside crate CARGO_TARGET if set else std tmp
        static N: Mutex<u32> = Mutex::new(0);
        let mut g = N.lock().unwrap();
        *g += 1;
        let base = std::env::temp_dir().join(format!("agentx-resource-{}-{}", tag, *g));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }
}
