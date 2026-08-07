//! 内存策略：memory.high / max / swappiness + OOM 档位。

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

/// memory.max 全局不得 > RAM×90%。
pub fn cap_memory_max(bytes: u64, total_ram: u64) -> u64 {
    let hard = total_ram.saturating_mul(90) / 100;
    bytes.min(hard).max(1)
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
            bg_high_pct = bg_high_pct.saturating_mul(7) / 10; // 压 30%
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

    // baseline high / max / swappiness
    for (tier, pct, swap) in [
        (
            "interactive",
            ix_high_pct,
            policy.tiers.interactive.swappiness,
        ),
        (
            "agent-task",
            policy.tiers.agent_task.mem_high_pct,
            policy.tiers.agent_task.swappiness,
        ),
        (
            "background",
            policy.tiers.background.mem_high_pct,
            policy.tiers.background.swappiness,
        ),
    ] {
        let high = cap_memory_max(total_ram.saturating_mul(pct as u64) / 100, total_ram);
        let maxb = cap_memory_max(total_ram.saturating_mul(90) / 100, total_ram);
        let _ = backend.write_memory_high(tier, high);
        let _ = backend.write_memory_max(tier, maxb);
        let _ = backend.write_swappiness(tier, swap);
    }

    // OOM preference: background first — surface as decision when oom_kill rises
    if let Some(kills) = backend.read_memory_oom_kill("background") {
        if kills > 0 {
            out.push(MemDecision {
                target: "background".into(),
                knob: "oom_preference".into(),
                from: "kernel".into(),
                to: "background_first".into(),
                reason: format!("memory.events oom_kill={kills}"),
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
        // interactive never gets cpu-style hard starve: still has memory.high set
        assert!(kn.contains_key("interactive/memory.high"));
    }
}
