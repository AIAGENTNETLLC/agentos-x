//! 策略表加载 + 热装（文件戳）。

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierPolicy {
    #[serde(default = "default_cpu_weight_interactive")]
    pub cpu_weight: u64,
    #[serde(default)]
    pub cpu_max_pct: Option<u32>,
    #[serde(default = "default_mem_high")]
    pub mem_high_pct: u32,
    #[serde(default = "default_swap")]
    pub swappiness: u32,
}

fn default_cpu_weight_interactive() -> u64 {
    1000
}
fn default_mem_high() -> u32 {
    30
}
fn default_swap() -> u32 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TiersPolicy {
    #[serde(default = "default_interactive")]
    pub interactive: TierPolicy,
    #[serde(default = "default_agent_task")]
    pub agent_task: TierPolicy,
    #[serde(default = "default_background")]
    pub background: TierPolicy,
}

fn default_interactive() -> TierPolicy {
    TierPolicy {
        cpu_weight: 1000,
        cpu_max_pct: None,
        mem_high_pct: 60,
        swappiness: 10,
    }
}
fn default_agent_task() -> TierPolicy {
    TierPolicy {
        cpu_weight: 500,
        cpu_max_pct: Some(80),
        mem_high_pct: 30,
        swappiness: 60,
    }
}
fn default_background() -> TierPolicy {
    TierPolicy {
        cpu_weight: 50,
        cpu_max_pct: Some(50),
        mem_high_pct: 10,
        swappiness: 100,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PsiThresholds {
    #[serde(default = "default_psi_cpu")]
    pub cpu_some_avg10: f64,
    #[serde(default = "default_psi_mem")]
    pub mem_some_avg10: f64,
}

fn default_psi_cpu() -> f64 {
    30.0
}
fn default_psi_mem() -> f64 {
    20.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuPolicy {
    #[serde(default = "default_gpu_budget")]
    pub app_budget_pct_per_sec: u32,
    #[serde(default = "default_gpu_window")]
    pub ledger_window_secs: u64,
}

fn default_gpu_budget() -> u32 {
    40
}
fn default_gpu_window() -> u64 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourcePolicy {
    #[serde(default)]
    pub tiers: TiersPolicy,
    #[serde(default = "default_psi")]
    pub psi: PsiThresholds,
    #[serde(default = "default_gpu")]
    pub gpu: GpuPolicy,
    #[serde(default = "default_protected")]
    pub protected: Vec<String>,
}

fn default_psi() -> PsiThresholds {
    PsiThresholds {
        cpu_some_avg10: 30.0,
        mem_some_avg10: 20.0,
    }
}
fn default_gpu() -> GpuPolicy {
    GpuPolicy {
        app_budget_pct_per_sec: 40,
        ledger_window_secs: 60,
    }
}
fn default_protected() -> Vec<String> {
    vec![
        "gdm".into(),
        "mutter".into(),
        "gnome-shell".into(),
        "agentx".into(),
    ]
}

impl Default for ResourcePolicy {
    fn default() -> Self {
        Self {
            tiers: TiersPolicy {
                interactive: default_interactive(),
                agent_task: default_agent_task(),
                background: default_background(),
            },
            psi: default_psi(),
            gpu: default_gpu(),
            protected: default_protected(),
        }
    }
}

impl Default for TiersPolicy {
    fn default() -> Self {
        Self {
            interactive: default_interactive(),
            agent_task: default_agent_task(),
            background: default_background(),
        }
    }
}

pub fn load_policy(storage: &Path) -> ResourcePolicy {
    let path = storage.join(crate::resource::POLICY_REL);
    // also try /opt/agentx absolute style if storage is /opt/agentx
    if let Ok(s) = std::fs::read_to_string(&path) {
        if let Ok(p) = serde_json::from_str::<ResourcePolicy>(&s) {
            return p;
        }
    }
    ResourcePolicy::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_matches_devplan() {
        let p = ResourcePolicy::default();
        assert_eq!(p.tiers.interactive.cpu_weight, 1000);
        assert_eq!(p.tiers.background.cpu_weight, 50);
        assert_eq!(p.psi.cpu_some_avg10, 30.0);
        assert_eq!(p.gpu.app_budget_pct_per_sec, 40);
        assert!(p.protected.iter().any(|x| x == "mutter"));
    }

    #[test]
    fn load_from_disk_overrides() {
        let dir = std::env::temp_dir().join(format!("agentx-pol-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let body = r#"{"tiers":{"background":{"cpu_weight":40,"mem_high_pct":8,"swappiness":100}},"psi":{"cpu_some_avg10":25,"mem_some_avg10":15}}"#;
        std::fs::write(dir.join("resource_policy.json"), body).unwrap();
        let p = load_policy(&dir);
        assert_eq!(p.tiers.background.cpu_weight, 40);
        assert_eq!(p.psi.cpu_some_avg10, 25.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
