//! 三档归层：interactive / agent-task / background。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Interactive,
    AgentTask,
    Background,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Interactive => "interactive",
            Tier::AgentTask => "agent-task",
            Tier::Background => "background",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub comm: String,
    pub cmdline: String,
    pub cgroup: String,
}

/// 归层规则：保底名单 / 焦点 / 已知 agent 任务名 → 否则 background。
pub fn classify_process(p: &ProcessInfo, focus_pid: Option<u32>, protected: &[String]) -> Tier {
    if focus_pid == Some(p.pid) {
        return Tier::Interactive;
    }
    let hay = format!("{} {}", p.comm, p.cmdline).to_ascii_lowercase();
    for name in protected {
        let n = name.to_ascii_lowercase();
        if hay.contains(&n) {
            return Tier::Interactive;
        }
    }
    // IM Talk / 对话推理
    if hay.contains("agentnet-im")
        || hay.contains("net.agentnet.talk")
        || hay.contains("im-desktop")
        || (hay.contains("agentx") && hay.contains("conversation"))
    {
        return Tier::Interactive;
    }
    // agent 任务
    if hay.contains("agent-task")
        || hay.contains("tool_executor")
        || hay.contains("office-suite")
        || hay.contains("embedding")
        || hay.contains("batch")
    {
        return Tier::AgentTask;
    }
    // 索引/同步
    if hay.contains("index")
        || hay.contains("housekeep")
        || hay.contains("sync")
        || hay.contains("logrotate")
    {
        return Tier::Background;
    }
    // 未知默认 background（宁低勿高）
    Tier::Background
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, comm: &str, cmd: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            comm: comm.into(),
            cmdline: cmd.into(),
            cgroup: String::new(),
        }
    }

    #[test]
    fn protected_and_focus() {
        let prot = vec!["mutter".into(), "gdm".into(), "agentx".into()];
        assert_eq!(
            classify_process(&p(1, "mutter", ""), None, &prot),
            Tier::Interactive
        );
        assert_eq!(
            classify_process(&p(9, "chrome", ""), Some(9), &prot),
            Tier::Interactive
        );
        assert_eq!(
            classify_process(&p(3, "stress-ng", "stress-ng --cpu 4"), None, &prot),
            Tier::Background
        );
        assert_eq!(
            classify_process(&p(4, "office", "office-suite-api"), None, &prot),
            Tier::AgentTask
        );
    }
}
