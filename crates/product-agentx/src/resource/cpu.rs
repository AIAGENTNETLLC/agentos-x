//! CPU 策略：cpu.weight / cpu.max + PSI 触发 + 防抖动还原。

use crate::resource::cgroup_fs::CgroupBackend;
use crate::resource::policy::ResourcePolicy;
use crate::resource::telemetry::PsiSnapshot;
use crate::resource::ResourceState;

#[derive(Debug, Clone)]
pub struct CpuDecision {
    pub target: String,
    pub knob: String,
    pub from: String,
    pub to: String,
    pub reason: String,
}

/// 应用 CPU 策略。高压：先压 background.cpu.max，再压 agent-task.weight。
/// 压力解除持续 3 拍 → 逐步还原（单拍一档）。
/// 焦点/对话中：interactive.weight 临时 2000。
pub fn apply_cpu_policy(
    backend: &dyn CgroupBackend,
    policy: &ResourcePolicy,
    psi: &PsiSnapshot,
    state: &mut ResourceState,
    trigger: &str,
    conversation_hot: bool,
) -> Vec<CpuDecision> {
    let mut out = Vec::new();
    let thr = policy.psi.cpu_some_avg10;
    let avg = psi.cpu_some_avg10.unwrap_or(0.0);

    // baseline weights
    let mut bg_max = policy.tiers.background.cpu_max_pct.unwrap_or(50);
    let mut at_weight = policy.tiers.agent_task.cpu_weight;
    let mut ix_weight = policy.tiers.interactive.cpu_weight;

    if conversation_hot {
        ix_weight = 2000;
    }

    if avg > thr {
        state.calm_cpu_ticks = 0;
        // step down: first bg max, then agent-task weight
        if state.last_cpu_step < 1 {
            bg_max = bg_max / 2; // 50→25
            state.last_cpu_step = 1;
            let from = backend
                .read_knob("background", "cpu.max")
                .unwrap_or_else(|| "50%".into());
            if backend.write_cpu_max("background", Some(bg_max)).is_ok() {
                out.push(CpuDecision {
                    target: "background".into(),
                    knob: "cpu.max".into(),
                    from,
                    to: format!("{bg_max}%"),
                    reason: format!("psi some avg10={avg:.1} > {thr} trigger={trigger}"),
                });
            }
        } else {
            at_weight = 100;
            state.last_cpu_step = 2;
            let from = backend
                .read_knob("agent-task", "cpu.weight")
                .unwrap_or_else(|| policy.tiers.agent_task.cpu_weight.to_string());
            if backend.write_cpu_weight("agent-task", at_weight).is_ok() {
                out.push(CpuDecision {
                    target: "agent-task".into(),
                    knob: "cpu.weight".into(),
                    from,
                    to: at_weight.to_string(),
                    reason: format!("psi some avg10={avg:.1} step2 trigger={trigger}"),
                });
            }
        }
    } else {
        state.calm_cpu_ticks = state.calm_cpu_ticks.saturating_add(1);
        if state.calm_cpu_ticks >= 3 && state.last_cpu_step > 0 {
            // restore one step
            if state.last_cpu_step >= 2 {
                at_weight = policy.tiers.agent_task.cpu_weight;
                state.last_cpu_step = 1;
                state.weight_callbacks_this_hour =
                    state.weight_callbacks_this_hour.saturating_add(1);
                if backend.write_cpu_weight("agent-task", at_weight).is_ok() {
                    out.push(CpuDecision {
                        target: "agent-task".into(),
                        knob: "cpu.weight".into(),
                        from: "100".into(),
                        to: at_weight.to_string(),
                        reason: "psi calm 3 ticks restore agent-task weight".into(),
                    });
                }
            } else {
                bg_max = policy.tiers.background.cpu_max_pct.unwrap_or(50);
                state.last_cpu_step = 0;
                if backend.write_cpu_max("background", Some(bg_max)).is_ok() {
                    out.push(CpuDecision {
                        target: "background".into(),
                        knob: "cpu.max".into(),
                        from: "25%".into(),
                        to: format!("{bg_max}%"),
                        reason: "psi calm 3 ticks restore background cpu.max".into(),
                    });
                }
            }
            state.calm_cpu_ticks = 0;
        }
    }

    // always ensure interactive weight (never cap interactive with cpu.max)
    let _ = backend.write_cpu_weight("interactive", ix_weight);
    if out.is_empty() && (avg > thr || conversation_hot || state.last_cpu_step > 0) {
        // still record interactive bump when hot
        if conversation_hot {
            out.push(CpuDecision {
                target: "interactive".into(),
                knob: "cpu.weight".into(),
                from: policy.tiers.interactive.cpu_weight.to_string(),
                to: ix_weight.to_string(),
                reason: "conversation_hot boost".into(),
            });
        }
    } else if out.is_empty() {
        // baseline apply once for cold start knobs
        let _ = backend.write_cpu_weight(
            "background",
            policy.tiers.background.cpu_weight,
        );
        let _ = backend.write_cpu_max(
            "background",
            policy.tiers.background.cpu_max_pct,
        );
        let _ = backend.write_cpu_weight("agent-task", policy.tiers.agent_task.cpu_weight);
        if let Some(pct) = policy.tiers.agent_task.cpu_max_pct {
            let _ = backend.write_cpu_max("agent-task", Some(pct));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::cgroup_fs::FakeCgroupBackend;

    #[test]
    fn high_psi_throttles_background() {
        let backend = FakeCgroupBackend::with_defaults();
        let policy = ResourcePolicy::default();
        let psi = PsiSnapshot {
            cpu_some_avg10: Some(41.2),
            ..Default::default()
        };
        let mut state = ResourceState::default();
        let ds = apply_cpu_policy(&backend, &policy, &psi, &mut state, "psi_cpu", false);
        assert!(!ds.is_empty());
        assert!(ds.iter().any(|d| d.target == "background" && d.knob == "cpu.max"));
        let kn = backend.knobs.lock().unwrap();
        assert_eq!(kn.get("background/cpu.max").map(|s| s.as_str()), Some("25%"));
    }

    #[test]
    fn never_sets_cpu_max_on_interactive() {
        let backend = FakeCgroupBackend::with_defaults();
        let policy = ResourcePolicy::default();
        let psi = PsiSnapshot {
            cpu_some_avg10: Some(99.0),
            ..Default::default()
        };
        let mut state = ResourceState::default();
        let _ = apply_cpu_policy(&backend, &policy, &psi, &mut state, "tick", true);
        let kn = backend.knobs.lock().unwrap();
        assert!(!kn.contains_key("interactive/cpu.max"));
    }
}
