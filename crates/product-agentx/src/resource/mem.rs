//! 内存策略：memory.high / max / swappiness + OOM 自研选杀闭环。

use crate::resource::cgroup_fs::CgroupBackend;
use crate::resource::policy::ResourcePolicy;
use crate::resource::telemetry::PsiSnapshot;
use crate::resource::ResourceState;

#[derive(Debug, Clone)]
pub struct MemDecision {
    pub target: String,
    pub knob: String,
    pub from: String,
    pub to: String,
    pub reason: String,
}

/// OOM 选杀一步（可测纯函数）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OomKillStep {
    pub pid: u32,
    /// 15 = SIGTERM, 9 = SIGKILL
    pub signal: i32,
    pub reason: String,
}

/// memory.max 全局不得 > RAM×90%。
pub fn cap_memory_max(bytes: u64, total_ram: u64) -> u64 {
    let hard = total_ram.saturating_mul(90) / 100;
    bytes.min(hard).max(1)
}

/// 自研选杀：仅从 `background` 档选受害者；interactive 永不入选。
/// 先 SIGTERM 一发；若 `already_term` 含该 pid 则升级 SIGKILL。
pub fn plan_oom_kills(
    background_pids: &[u32],
    protected_pids: &[u32],
    already_term: &[u32],
    max_victims: usize,
) -> Vec<OomKillStep> {
    let mut out = Vec::new();
    for &pid in background_pids {
        if pid == 0 || protected_pids.contains(&pid) {
            continue;
        }
        if already_term.contains(&pid) {
            out.push(OomKillStep {
                pid,
                signal: 9,
                reason: "oom escalate SIGKILL after SIGTERM".into(),
            });
        } else {
            out.push(OomKillStep {
                pid,
                signal: 15,
                reason: "oom prefer background SIGTERM".into(),
            });
        }
        if out.len() >= max_victims {
            break;
        }
    }
    out
}

pub fn apply_mem_policy(
    backend: &dyn CgroupBackend,
    policy: &ResourcePolicy,
    psi: &PsiSnapshot,
    state: &mut ResourceState,
    trigger: &str,
    total_ram: u64,
) -> Vec<MemDecision> {
    let mut out = Vec::new();
    let thr = policy.psi.mem_some_avg10;
    let avg = psi.mem_some_avg10.unwrap_or(0.0);

    let mut bg_high_pct = policy.tiers.background.mem_high_pct;
    let mut at_high_pct = policy.tiers.agent_task.mem_high_pct;
    let ix_high_pct = policy.tiers.interactive.mem_high_pct;

    if avg > thr {
        state.calm_mem_ticks = 0;
        if state.last_mem_step < 1 {
            bg_high_pct = bg_high_pct.saturating_mul(7) / 10;
            state.last_mem_step = 1;
            let bytes = total_ram.saturating_mul(bg_high_pct as u64) / 100;
            let bytes = cap_memory_max(bytes, total_ram);
            let from = backend
                .read_knob("background", "memory.high")
                .unwrap_or_else(|| "default".into());
            if backend.write_memory_high("background", bytes).is_ok() {
                out.push(MemDecision {
                    target: "background".into(),
                    knob: "memory.high".into(),
                    from,
                    to: bytes.to_string(),
                    reason: format!("psi mem some avg10={avg:.1} > {thr} trigger={trigger}"),
                });
            }
        } else {
            at_high_pct = at_high_pct.saturating_mul(7) / 10;
            state.last_mem_step = 2;
            let bytes = total_ram.saturating_mul(at_high_pct as u64) / 100;
            let bytes = cap_memory_max(bytes, total_ram);
            if backend.write_memory_high("agent-task", bytes).is_ok() {
                out.push(MemDecision {
                    target: "agent-task".into(),
                    knob: "memory.high".into(),
                    from: "default".into(),
                    to: bytes.to_string(),
                    reason: format!("psi mem step2 avg10={avg:.1}"),
                });
            }
        }
    } else {
        state.calm_mem_ticks = state.calm_mem_ticks.saturating_add(1);
        if state.calm_mem_ticks >= 3 && state.last_mem_step > 0 {
            state.last_mem_step = state.last_mem_step.saturating_sub(1);
            state.calm_mem_ticks = 0;
            let pct = if state.last_mem_step == 0 {
                policy.tiers.background.mem_high_pct
            } else {
                policy.tiers.agent_task.mem_high_pct
            };
            let target = if state.last_mem_step == 0 {
                "background"
            } else {
                "agent-task"
            };
            let bytes = cap_memory_max(total_ram.saturating_mul(pct as u64) / 100, total_ram);
            if backend.write_memory_high(target, bytes).is_ok() {
                out.push(MemDecision {
                    target: target.into(),
                    knob: "memory.high".into(),
                    from: "reduced".into(),
                    to: bytes.to_string(),
                    reason: "psi mem calm restore".into(),
                });
            }
        }
    }

    // baseline high / max / swappiness + oom.group
    for (tier, pct, swap, oom_group) in [
        (
            "interactive",
            ix_high_pct,
            policy.tiers.interactive.swappiness,
            false,
        ),
        (
            "agent-task",
            policy.tiers.agent_task.mem_high_pct,
            policy.tiers.agent_task.swappiness,
            false,
        ),
        (
            "background",
            policy.tiers.background.mem_high_pct,
            policy.tiers.background.swappiness,
            true,
        ),
    ] {
        let high = cap_memory_max(total_ram.saturating_mul(pct as u64) / 100, total_ram);
        let maxb = cap_memory_max(total_ram.saturating_mul(90) / 100, total_ram);
        let _ = backend.write_memory_high(tier, high);
        let _ = backend.write_memory_max(tier, maxb);
        let _ = backend.write_swappiness(tier, swap);
        if backend.write_oom_group(tier, oom_group).is_ok() && oom_group {
            out.push(MemDecision {
                target: tier.into(),
                knob: "memory.oom.group".into(),
                from: "0".into(),
                to: "1".into(),
                reason: "background OOM group first".into(),
            });
        }
    }

    // oom_score_adj: background 500 · interactive -500
    for pid in backend.list_tier_pids("background") {
        if backend.set_oom_score_adj(pid, 500).is_ok() {
            out.push(MemDecision {
                target: format!("pid:{pid}"),
                knob: "oom_score_adj".into(),
                from: "0".into(),
                to: "500".into(),
                reason: "background prefer kernel OOM".into(),
            });
        }
    }
    for pid in backend.list_tier_pids("interactive") {
        let _ = backend.set_oom_score_adj(pid, -500);
    }

    // P2 自研选杀闭环：PSI 高压或已有 oom_kill 计数 → SIGTERM→SIGKILL background
    let need_kill = avg > thr
        || backend
            .read_memory_oom_kill("background")
            .unwrap_or(0)
            > 0
        || backend.read_memory_oom_kill("agent-task").unwrap_or(0) > 0;
    if need_kill {
        let bg = backend.list_tier_pids("background");
        let protected = backend.list_tier_pids("interactive");
        let already = state.oom_term_sent.clone();
        let steps = plan_oom_kills(&bg, &protected, &already, 2);
        for step in steps {
            if backend.signal_process(step.pid, step.signal).is_ok() {
                if step.signal == 15 {
                    if !state.oom_term_sent.contains(&step.pid) {
                        state.oom_term_sent.push(step.pid);
                    }
                } else {
                    state.oom_term_sent.retain(|p| *p != step.pid);
                }
                out.push(MemDecision {
                    target: format!("pid:{}", step.pid),
                    knob: if step.signal == 9 {
                        "sigkill".into()
                    } else {
                        "sigterm".into()
                    },
                    from: "alive".into(),
                    to: step.signal.to_string(),
                    reason: step.reason,
                });
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::cgroup_fs::FakeCgroupBackend;

    #[test]
    fn memory_max_capped_at_90pct() {
        let ram = 10_000u64;
        assert_eq!(cap_memory_max(9_500, ram), 9_000);
        assert_eq!(cap_memory_max(1_000, ram), 1_000);
    }

    #[test]
    fn high_mem_psi_lowers_background_high() {
        let backend = FakeCgroupBackend::with_defaults();
        let policy = ResourcePolicy::default();
        let psi = PsiSnapshot {
            mem_some_avg10: Some(33.0),
            ..Default::default()
        };
        let mut state = ResourceState::default();
        let ram = 8 * 1024 * 1024 * 1024u64;
        let ds = apply_mem_policy(&backend, &policy, &psi, &mut state, "psi_mem", ram);
        assert!(ds.iter().any(|d| d.knob == "memory.high" && d.target == "background"));
        let kn = backend.knobs.lock().unwrap();
        assert!(kn.contains_key("background/memory.high"));
        assert!(kn.contains_key("interactive/memory.high"));
        assert_eq!(
            kn.get("background/memory.oom.group").map(|s| s.as_str()),
            Some("1")
        );
    }

    #[test]
    fn plan_oom_prefers_background_sigterm_then_kill() {
        let steps = plan_oom_kills(&[42, 43], &[1], &[], 2);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].signal, 15);
        assert_eq!(steps[0].pid, 42);
        let steps2 = plan_oom_kills(&[42], &[1], &[42], 1);
        assert_eq!(steps2[0].signal, 9);
    }

    #[test]
    fn apply_mem_oom_closed_loop_signals_background() {
        let mut backend = FakeCgroupBackend::with_defaults();
        backend.attach_process("background", 9001).unwrap();
        backend.attach_process("interactive", 1).unwrap();
        backend.psi_mem_some_avg10 = 50.0;
        let policy = ResourcePolicy::default();
        let psi = PsiSnapshot {
            mem_some_avg10: Some(50.0),
            ..Default::default()
        };
        let mut state = ResourceState::default();
        let ds = apply_mem_policy(
            &backend,
            &policy,
            &psi,
            &mut state,
            "oom",
            8 * 1024 * 1024 * 1024,
        );
        assert!(
            ds.iter().any(|d| d.knob == "sigterm" && d.target == "pid:9001"),
            "expected SIGTERM on background pid, got {ds:?}"
        );
        let sigs = backend.signals.lock().unwrap();
        assert!(sigs.iter().any(|(p, s)| *p == 9001 && *s == 15));
        // interactive never signaled
        assert!(!sigs.iter().any(|(p, _)| *p == 1));
        // second pass escalates
        drop(sigs);
        let ds2 = apply_mem_policy(
            &backend,
            &policy,
            &psi,
            &mut state,
            "oom",
            8 * 1024 * 1024 * 1024,
        );
        assert!(ds2.iter().any(|d| d.knob == "sigkill"));
    }
}
