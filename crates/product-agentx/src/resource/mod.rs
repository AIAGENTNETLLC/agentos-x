//! agent 全局资源调度子系统（CPU / 内存 / GPU）
//!
//! 真源：`delivery/DEVPLAN_agent全局资源调度_CPU内存GPU_2026-08-07.md`
//! 阶段：P0 遥测 → P1 cgroup 编排 → P2 策略闭环 → P3 GPU L1–L2
//!
//! kill-switch：
//! - `AGENTX_RESOURCE_MANAGER`：总闸 · **缺省 on**（仅 P0 遥测）；`off` 零 I/O
//! - `AGENTX_RESOURCE_CPU` / `_MEM` / `_GPU`：写路径分闸 · **缺省 off**（P0 零行为变更）
//! - 写 cgroup / 选杀 / GPU 降帧 须 manager=on **且** 对应分闸 `=on`
//!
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
    /// 从环境变量读取。
    /// - manager：缺省 **on**（P0 遥测）
    /// - cpu/mem/gpu：缺省 **off**（P0 零写；显式 `=on` 才开写路径）
    pub fn from_env() -> Self {
        Self {
            manager: env_flag_default_on("AGENTX_RESOURCE_MANAGER"),
            cpu: env_flag_default_off("AGENTX_RESOURCE_CPU"),
            mem: env_flag_default_off("AGENTX_RESOURCE_MEM"),
            gpu: env_flag_default_off("AGENTX_RESOURCE_GPU"),
        }
    }

    /// 仅遥测（测 P0）：manager on，写全 off。
    pub fn p0_readonly() -> Self {
        Self {
            manager: true,
            cpu: false,
            mem: false,
            gpu: false,
        }
    }

    /// 全写开（测 P1+）。
    pub fn all_writes_on() -> Self {
        Self {
            manager: true,
            cpu: true,
            mem: true,
            gpu: true,
        }
    }
}

fn parse_bool_env(raw: &str) -> Option<bool> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "off" | "0" | "false" | "no" => Some(false),
        "on" | "1" | "true" | "yes" => Some(true),
        _ => None,
    }
}

/// 缺省 on：仅显式 off 关闭。
fn env_flag_default_on(key: &str) -> bool {
    match std::env::var(key) {
        Ok(v) => parse_bool_env(&v).unwrap_or(true),
        Err(_) => true,
    }
}

/// 缺省 off：仅显式 on 打开（P0 零写默认）。
fn env_flag_default_off(key: &str) -> bool {
    match std::env::var(key) {
        Ok(v) => parse_bool_env(&v).unwrap_or(false),
        Err(_) => false,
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

/// 状态机（防抖动）：连续解除压力拍数 + OOM 已发 SIGTERM 的 pid。
#[derive(Debug, Default, Clone)]
pub struct ResourceState {
    pub calm_cpu_ticks: u32,
    pub calm_mem_ticks: u32,
    pub last_cpu_step: i32,
    pub last_mem_step: i32,
    pub weight_callbacks_this_hour: u32,
    pub hour_bucket: i64,
    /// 已发 SIGTERM、下一拍可升 SIGKILL 的 background pid。
    pub oom_term_sent: Vec<u32>,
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

    // classify (P1) — always compute; attach only when cpu|mem write enabled
    let tiers: Vec<(u32, Tier)> = processes
        .iter()
        .filter(|p| p.pid != 0)
        .map(|p| {
            let t = classify_process(p, focus_pid, &policy.protected);
            (p.pid, t)
        })
        .collect();

    // P1 归层执行：写 cgroup.procs（须 cpu 或 mem 写闸开；纯 P0 不碰）
    if switches.cpu || switches.mem {
        for (pid, tier) in &tiers {
            let name = tier.as_str();
            match backend.attach_process(name, *pid) {
                Ok(()) => {
                    decisions.push(DecisionRecord {
                        ts: ts.clone(),
                        trigger: trigger.into(),
                        target: format!("pid:{pid}"),
                        knob: "cgroup.procs".into(),
                        from: "unclassified".into(),
                        to: name.into(),
                        reason: if focus_pid == Some(*pid) {
                            "focus re-tier".into()
                        } else {
                            format!("classify→{name}")
                        },
                    });
                }
                Err(e) => {
                    tracing::debug!(target: "resource_manager", pid, tier=name, err=%e, "attach skip");
                }
            }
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
    let backend = LiveCgroupBackend::new()
        .with_frame_drop_dir(storage.join("evidence/resource"));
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
    #[derive(Serialize)]
    struct S {
        calm_cpu_ticks: u32,
        calm_mem_ticks: u32,
        last_cpu_step: i32,
        last_mem_step: i32,
        weight_callbacks_this_hour: u32,
        hour_bucket: i64,
        oom_term_sent: Vec<u32>,
    }
    let s = S {
        calm_cpu_ticks: state.calm_cpu_ticks,
        calm_mem_ticks: state.calm_mem_ticks,
        last_cpu_step: state.last_cpu_step,
        last_mem_step: state.last_mem_step,
        weight_callbacks_this_hour: state.weight_callbacks_this_hour,
        hour_bucket: state.hour_bucket,
        oom_term_sent: state.oom_term_sent.clone(),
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
            #[serde(default)]
            oom_term_sent: Vec<u32>,
        }
        let s = S::deserialize(deserializer)?;
        Ok(ResourceState {
            calm_cpu_ticks: s.calm_cpu_ticks,
            calm_mem_ticks: s.calm_mem_ticks,
            last_cpu_step: s.last_cpu_step,
            last_mem_step: s.last_mem_step,
            weight_callbacks_this_hour: s.weight_callbacks_this_hour,
            hour_bucket: s.hour_bucket,
            oom_term_sent: s.oom_term_sent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::cgroup_fs::FakeCgroupBackend;
    use crate::resource::classify::ProcessInfo;
    use std::sync::Mutex;

    fn tempfile_dir(tag: &str) -> PathBuf {
        static N: Mutex<u32> = Mutex::new(0);
        let mut g = N.lock().unwrap();
        *g += 1;
        let base = std::env::temp_dir().join(format!("agentx-resource-{}-{}", tag, *g));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    fn proc(pid: u32, comm: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            comm: comm.into(),
            cmdline: comm.into(),
            cgroup: String::new(),
        }
    }

    // ─── P0 ───
    #[test]
    fn p0_kill_switch_manager_off_zero_files() {
        let dir = tempfile_dir("p0-off");
        let backend = FakeCgroupBackend::with_defaults();
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            KillSwitches {
                manager: false,
                cpu: true,
                mem: true,
                gpu: true,
            },
            &backend,
            &mut state,
            "tick",
            None,
            &[proc(1, "stress")],
            8 << 30,
        );
        assert!(!r.manager_enabled);
        assert!(!r.telemetry_written);
        assert!(!dir.join(TELEMETRY_EVIDENCE_REL).exists());
        assert!(backend.tier_procs.lock().unwrap().is_empty());
    }

    #[test]
    fn p0_readonly_telemetry_no_cgroup_writes() {
        let dir = tempfile_dir("p0-ro");
        let mut backend = FakeCgroupBackend::with_defaults();
        backend.psi_cpu_some_avg10 = 99.0;
        backend.psi_mem_some_avg10 = 99.0;
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            KillSwitches::p0_readonly(),
            &backend,
            &mut state,
            "tick",
            Some(7),
            &[proc(7, "chrome"), proc(8, "stress-ng")],
            8 << 30,
        );
        assert!(r.manager_enabled);
        assert!(r.telemetry_written);
        assert_eq!(r.decisions, 0, "P0 must not emit write decisions");
        assert!(
            backend.knobs.lock().unwrap().is_empty(),
            "P0 must not write cgroup knobs"
        );
        assert!(
            backend.tier_procs.lock().unwrap().is_empty(),
            "P0 must not attach procs"
        );
        assert!(backend.signals.lock().unwrap().is_empty());
        assert!(backend.frame_drops.lock().unwrap().is_empty());
        let body = std::fs::read_to_string(dir.join(TELEMETRY_EVIDENCE_REL)).unwrap();
        assert!(body.contains("psi") || body.contains("cpu_some"));
    }

    #[test]
    fn p0_write_switches_default_off() {
        // 无环境变量时：manager on · cpu/mem/gpu off
        std::env::remove_var("AGENTX_RESOURCE_MANAGER");
        std::env::remove_var("AGENTX_RESOURCE_CPU");
        std::env::remove_var("AGENTX_RESOURCE_MEM");
        std::env::remove_var("AGENTX_RESOURCE_GPU");
        let s = KillSwitches::from_env();
        assert!(s.manager);
        assert!(!s.cpu);
        assert!(!s.mem);
        assert!(!s.gpu);
    }

    // ─── P1 ───
    #[test]
    fn p1_classify_attaches_to_cgroup_procs() {
        let dir = tempfile_dir("p1-attach");
        let backend = FakeCgroupBackend::with_defaults();
        let mut state = ResourceState::default();
        let procs = vec![
            proc(100, "mutter"),
            proc(200, "stress-ng"),
            proc(300, "office-suite-api"),
        ];
        let r = tick_once(
            &dir,
            KillSwitches {
                manager: true,
                cpu: true,
                mem: false,
                gpu: false,
            },
            &backend,
            &mut state,
            "tick",
            None,
            &procs,
            8 << 30,
        );
        assert!(r.decisions >= 3);
        let map = backend.tier_procs.lock().unwrap();
        assert!(
            map.get("interactive")
                .map(|v| v.contains(&100))
                .unwrap_or(false),
            "mutter → interactive: {map:?}"
        );
        assert!(
            map.get("background")
                .map(|v| v.contains(&200))
                .unwrap_or(false),
            "stress → background: {map:?}"
        );
        assert!(
            map.get("agent-task")
                .map(|v| v.contains(&300))
                .unwrap_or(false),
            "office → agent-task: {map:?}"
        );
        let dec = std::fs::read_to_string(dir.join(DECISIONS_EVIDENCE_REL)).unwrap();
        assert!(dec.contains("cgroup.procs"));
    }

    #[test]
    fn p1_cpu_writes_decision_on_high_psi() {
        let dir = tempfile_dir("p1-cpu");
        let mut backend = FakeCgroupBackend::with_defaults();
        backend.psi_cpu_some_avg10 = 45.0;
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            KillSwitches {
                manager: true,
                cpu: true,
                mem: false,
                gpu: false,
            },
            &backend,
            &mut state,
            "psi_cpu",
            None,
            &[],
            8 << 30,
        );
        assert!(r.decisions >= 1);
        let kn = backend.knobs.lock().unwrap();
        assert_eq!(kn.get("background/cpu.max").map(|s| s.as_str()), Some("25%"));
    }

    #[test]
    fn p1_focus_retiers_process() {
        let dir = tempfile_dir("p1-focus");
        let backend = FakeCgroupBackend::with_defaults();
        let mut state = ResourceState::default();
        let procs = vec![proc(55, "chrome")];
        let _ = tick_once(
            &dir,
            KillSwitches {
                manager: true,
                cpu: true,
                mem: false,
                gpu: false,
            },
            &backend,
            &mut state,
            "focus",
            Some(55),
            &procs,
            8 << 30,
        );
        let map = backend.tier_procs.lock().unwrap();
        assert!(
            map.get("interactive")
                .map(|v| v.contains(&55))
                .unwrap_or(false)
        );
        let dec = std::fs::read_to_string(dir.join(DECISIONS_EVIDENCE_REL)).unwrap();
        assert!(dec.contains("focus re-tier") || dec.contains("interactive"));
    }

    // ─── P2 ───
    #[test]
    fn p2_oom_closed_loop_sigterm_then_sigkill() {
        let dir = tempfile_dir("p2-oom");
        let mut backend = FakeCgroupBackend::with_defaults();
        backend.psi_mem_some_avg10 = 55.0;
        let mut state = ResourceState::default();
        let procs = vec![proc(1, "mutter"), proc(9001, "indexer")];
        let r1 = tick_once(
            &dir,
            KillSwitches {
                manager: true,
                cpu: false,
                mem: true,
                gpu: false,
            },
            &backend,
            &mut state,
            "psi_mem",
            None,
            &procs,
            8 << 30,
        );
        assert!(r1.decisions >= 1);
        let kn = backend.knobs.lock().unwrap();
        assert_eq!(
            kn.get("background/memory.oom.group").map(|s| s.as_str()),
            Some("1")
        );
        drop(kn);
        // indexer classified background then SIGTERM
        let sigs = backend.signals.lock().unwrap().clone();
        assert!(
            sigs.iter().any(|(p, s)| *p == 9001 && *s == 15),
            "expected SIGTERM 9001, got {sigs:?}"
        );
        assert!(!sigs.iter().any(|(p, _)| *p == 1));
        // second tick escalates
        let r2 = tick_once(
            &dir,
            KillSwitches {
                manager: true,
                cpu: false,
                mem: true,
                gpu: false,
            },
            &backend,
            &mut state,
            "psi_mem",
            None,
            &procs,
            8 << 30,
        );
        assert!(r2.decisions >= 1);
        let sigs2 = backend.signals.lock().unwrap().clone();
        assert!(
            sigs2.iter().any(|(p, s)| *p == 9001 && *s == 9),
            "expected SIGKILL escalate, got {sigs2:?}"
        );
    }

    #[test]
    fn p2_fail_open_manager_off_stops_writes_mid_pressure() {
        let dir = tempfile_dir("p2-failopen");
        let mut backend = FakeCgroupBackend::with_defaults();
        backend.psi_cpu_some_avg10 = 80.0;
        let mut state = ResourceState::default();
        // first with writes
        let _ = tick_once(
            &dir,
            KillSwitches::all_writes_on(),
            &backend,
            &mut state,
            "tick",
            None,
            &[proc(2, "bg")],
            8 << 30,
        );
        let knobs_before = backend.knobs.lock().unwrap().len();
        assert!(knobs_before > 0);
        // manager off → zero new I/O (tele not written; knobs frozen)
        let knobs_snap = backend.knobs.lock().unwrap().clone();
        let r = tick_once(
            &dir,
            KillSwitches {
                manager: false,
                cpu: true,
                mem: true,
                gpu: true,
            },
            &backend,
            &mut state,
            "tick",
            None,
            &[proc(2, "bg")],
            8 << 30,
        );
        assert!(!r.manager_enabled);
        assert_eq!(*backend.knobs.lock().unwrap(), knobs_snap);
    }

    // ─── P3 ───
    #[test]
    fn p3_gpu_soft_fairness_records_frame_drop() {
        let dir = tempfile_dir("p3-gpu");
        let mut backend = FakeCgroupBackend::with_defaults();
        {
            let mut g = backend.gpu.lock().unwrap();
            g.insert(100, 90);
            g.insert(200, 10);
        }
        let mut state = ResourceState::default();
        let r = tick_once(
            &dir,
            KillSwitches {
                manager: true,
                cpu: false,
                mem: false,
                gpu: true,
            },
            &backend,
            &mut state,
            "tick",
            None,
            &[],
            8 << 30,
        );
        assert!(r.decisions >= 1);
        assert!(dir.join(GPU_LEDGER_REL).exists());
        let drops = backend.frame_drop_log();
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].0, 100);
        let dec = std::fs::read_to_string(dir.join(DECISIONS_EVIDENCE_REL)).unwrap();
        assert!(dec.contains("frame_drop"));
    }
}
