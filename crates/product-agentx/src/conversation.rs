//! AgentX product/conversation：对话能力契约的 product 壳。
//! 类型/trait/engine/解析辅助实际定义在 `agentx_soul::conversation`；风险评估+审批门在
//! `agentx_soul::security`；SSRF guard 在 `agentx_mechanism::network`；工具执行器
//! `SystemAgentXToolExecutor` 在 `crate::tool_executor`。此处仅 re-export 保持旧调用路径
//! （`crate::conversation::X`），调用方零改。WP-6 三层归位收尾壳。

pub use agentx_soul::conversation::{
    AgentXConversationError, AgentXConversationInput, AgentXConversationModelOutput,
    AgentXConversationReceipt, AgentXConversationToolCall, AgentXConversationToolExecutor,
    AgentXConversationToolResult, ConversationAutonomyEngine, LlmConfig,
};
pub use agentx_soul::security::{
    assess_action_risk, operator_allows_tool, operator_direct_execution_allowed,
    requires_approval_for_native_call, ActionRisk,
};
pub use agentx_mechanism::network::{ip_is_disallowed, validate_public_fetch_url};
pub use crate::tool_executor::SystemAgentXToolExecutor;

// ─── agentic loop 轮次耗尽保底（im_conversation / platform task 两处共用）────────────
//
// 背景（2026-08-04 用户实证）：模型连续请求工具直到轮次耗尽时，旧行为直接返回
// 「已执行 N 轮工具调用但未获得最终回复，请缩短任务范围重试」——用户看不到任何已做
// 工作，等同假死。现两级保底：
//   ① 禁工具收尾调用（AGENTIC_WRAP_UP_PROMPT + complete_chat(tools=&[])）让模型
//      基于已执行工具结果直接总结——多数情况下能给出有用回复；
//   ② 收尾也失败/为空 → tool_loop_exhausted_fallback 生成工具执行摘要，拒绝盲摆烂。

/// 轮次耗尽后的「禁工具收尾」提示词：强制模型基于已执行工具结果直接总结。
pub const AGENTIC_WRAP_UP_PROMPT: &str =
    "（系统指令）工具调用轮次已用完，禁止再调用任何工具。\
     请基于以上已执行的工具结果，直接用中文给出最终回复：\
     已完成了什么、对用户问题的回答是什么；若任务未完成，说明卡在哪一步、用户可以怎么继续。";

/// 收尾调用也失败/为空时的最终兜底文案：列出已执行工具与状态 + 最近错误摘要。
pub fn tool_loop_exhausted_fallback(
    results: &[AgentXConversationToolResult],
    max_turns: usize,
) -> String {
    let mut counts: std::collections::BTreeMap<(String, String), usize> =
        std::collections::BTreeMap::new();
    for r in results {
        *counts
            .entry((r.tool_name.clone(), r.status.clone()))
            .or_insert(0) += 1;
    }
    let tools_desc = if counts.is_empty() {
        "无工具执行记录".to_string()
    } else {
        counts
            .iter()
            .map(|((name, status), n)| format!("{name}({status})×{n}"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let last_err = results
        .iter()
        .rev()
        .find_map(|r| r.error.as_ref())
        .map(|e| {
            let short: String = e.chars().take(160).collect();
            format!("最近一次错误：{short}。")
        })
        .unwrap_or_default();
    format!(
        "已执行 {max_turns} 轮工具调用（{tools_desc}），任务未能在轮次预算内收敛。{last_err}\
         建议把任务拆小后重试，或明确指定单步目标。"
    )
}

// ─── 自驱路径健康卫士（2026-08-05 用户拍板：自驱不设硬轮次上限，靠多维健康检测兜底）──────
//
// 设计哲学：
//   用户原话——「大模型在接到任务后，完成任务后自然而然会停止，不要设置限制」。
//   自驱路径属无人值守场景，旧 `MAX_AGENTIC_TURNS=6` 卡死了大量正常长任务。
//   现改：自驱路径用 `loop {}` 不设硬轮次上限，靠 SelfDriveHealthGuard 四维指标兜底，
//   任一指标越线即判不健康 → 触发现有 AGENTIC_WRAP_UP_PROMPT 收尾（让模型总结已做工作）。
//
// 与死循环检测（连续两轮相同 tool_calls → break）互补：
//   - 死循环检测：拦"完全相同"的相邻两轮（精准但窄）
//   - 健康卫士循环模式指标：拦"最近 N 轮签名集合过小"（拦 3-4 工具间循环·更宽松）
//
// 与 IM 路径（MAX_AGENTIC_TURNS=200）的区别：
//   - IM 有人在环等回复，硬上限防卡死即可，无需多维监控
//   - 自驱无人值守，需多维健康指标（时间/工具次数/连续失败/循环模式）综合判定

/// 健康判定结果。
#[derive(Debug, Clone)]
pub enum HealthStatus {
    /// 健康，继续循环。
    Healthy,
    /// 不健康，应触发收尾。`reason` 供日志/回执可观测性。
    Unhealthy(String),
}

/// 自驱 agentic loop 健康卫士。
///
/// 四维指标（任一越线即 Unhealthy）：
/// 1. **时间预算**：`AGENTX_SELF_DRIVE_MAX_SECS`（默认 1800=30min）—— 防卡死
/// 2. **工具调用累计**：`AGENTX_SELF_DRIVE_MAX_TOOL_CALLS`（默认 1000）—— 纯兜底防极端，非轮次上限
/// 3. **连续失败**：`AGENTX_SELF_DRIVE_MAX_CONSEC_ERRORS`（默认 10）—— 防模型在错误工具上乱试
/// 4. **循环模式**：最近 `LOOP_WINDOW`（默认 5）轮签名中不同签名数 < `LOOP_MIN_UNIQUE`（默认 3）
///    —— 拦 3-4 工具间循环（死循环检测只拦相邻两轮完全相同）
pub struct SelfDriveHealthGuard {
    started_at: std::time::Instant,
    tool_call_count: usize,
    consecutive_errors: usize,
    recent_sigs: std::collections::VecDeque<String>,
    max_secs: u64,
    max_tool_calls: usize,
    max_consec_errors: usize,
    loop_window: usize,
    loop_min_unique: usize,
}

impl Default for SelfDriveHealthGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl SelfDriveHealthGuard {
    /// 构造健康卫士，配置从 env 读（缺省用默认值）。
    pub fn new() -> Self {
        fn env_or(name: &str, default: u64) -> u64 {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .filter(|v| *v > 0)
                .unwrap_or(default)
        }
        Self {
            started_at: std::time::Instant::now(),
            tool_call_count: 0,
            consecutive_errors: 0,
            recent_sigs: std::collections::VecDeque::with_capacity(8),
            max_secs: env_or("AGENTX_SELF_DRIVE_MAX_SECS", 1800),
            max_tool_calls: env_or("AGENTX_SELF_DRIVE_MAX_TOOL_CALLS", 1000) as usize,
            max_consec_errors: env_or("AGENTX_SELF_DRIVE_MAX_CONSEC_ERRORS", 10) as usize,
            loop_window: 5,
            loop_min_unique: 3,
        }
    }

    /// 记录一次工具调用结果 + 该轮签名（用于循环模式检测）。
    ///
    /// `status` = 工具执行 status 字段（"completed" / "failed" / "approval_required" 等）。
    /// `call_sig` = 该轮所有 tool_calls 的签名（与死循环检测同款·name:arguments 拼接）。
    pub fn record_tool_call(&mut self, status: &str, call_sig: String) {
        self.tool_call_count += 1;
        if status == "completed" {
            self.consecutive_errors = 0;
        } else {
            self.consecutive_errors += 1;
        }
        self.recent_sigs.push_back(call_sig);
        if self.recent_sigs.len() > self.loop_window {
            self.recent_sigs.pop_front();
        }
    }

    /// 当前健康判定。建议每轮 complete_chat 前调用。
    pub fn check(&self) -> HealthStatus {
        let elapsed = self.started_at.elapsed().as_secs();
        if elapsed > self.max_secs {
            return HealthStatus::Unhealthy(format!(
                "时间预算超限：{elapsed}s > {max}s",
                max = self.max_secs
            ));
        }
        if self.tool_call_count > self.max_tool_calls {
            return HealthStatus::Unhealthy(format!(
                "工具调用累计超限：{n} > {max}",
                n = self.tool_call_count,
                max = self.max_tool_calls
            ));
        }
        if self.consecutive_errors >= self.max_consec_errors {
            return HealthStatus::Unhealthy(format!(
                "连续工具失败：{n} 次（≥ {max}）",
                n = self.consecutive_errors,
                max = self.max_consec_errors
            ));
        }
        if self.recent_sigs.len() >= self.loop_window {
            let unique: std::collections::HashSet<&String> =
                self.recent_sigs.iter().collect();
            if unique.len() < self.loop_min_unique {
                return HealthStatus::Unhealthy(format!(
                    "循环模式检测：最近 {window} 轮仅 {unique} 种不同签名（< {min}）",
                    window = self.loop_window,
                    unique = unique.len(),
                    min = self.loop_min_unique
                ));
            }
        }
        HealthStatus::Healthy
    }

    /// 累计工具调用次数（供日志/回执）。
    pub fn tool_call_count(&self) -> usize {
        self.tool_call_count
    }
}

#[cfg(test)]
mod agentic_fallback_tests {
    use super::*;

    fn r(name: &str, status: &str, err: Option<&str>) -> AgentXConversationToolResult {
        AgentXConversationToolResult {
            tool_name: name.to_string(),
            status: status.to_string(),
            output: serde_json::json!({}),
            evidence_refs: vec![],
            error: err.map(|s| s.to_string()),
        }
    }

    #[test]
    fn fallback_lists_tool_counts_and_last_error() {
        let results = vec![
            r("web.search", "completed", None),
            r("web.search", "failed", Some("timeout")),
            r("fs.read", "completed", None),
        ];
        let out = tool_loop_exhausted_fallback(&results, 8);
        assert!(out.contains("8 轮"));
        assert!(out.contains("web.search(completed)×1"));
        assert!(out.contains("web.search(failed)×1"));
        assert!(out.contains("fs.read(completed)×1"));
        assert!(out.contains("最近一次错误：timeout"));
    }

    #[test]
    fn fallback_handles_empty_results() {
        let out = tool_loop_exhausted_fallback(&[], 8);
        assert!(out.contains("无工具执行记录"));
        assert!(!out.contains("最近一次错误"));
    }
}

#[cfg(test)]
mod health_guard_tests {
    use super::*;

    #[test]
    fn fresh_guard_is_healthy() {
        let g = SelfDriveHealthGuard::new();
        assert!(matches!(g.check(), HealthStatus::Healthy));
    }

    #[test]
    fn consecutive_errors_trip_guard() {
        let mut g = SelfDriveHealthGuard::new();
        g.max_consec_errors = 3; // 加速测试
        for _ in 0..3 {
            g.record_tool_call("failed", "tool_a:{}".to_string());
        }
        assert!(matches!(g.check(), HealthStatus::Unhealthy(_)));
    }

    #[test]
    fn completed_resets_consecutive_errors() {
        let mut g = SelfDriveHealthGuard::new();
        g.max_consec_errors = 3;
        g.record_tool_call("failed", "a".to_string());
        g.record_tool_call("failed", "b".to_string());
        g.record_tool_call("completed", "c".to_string()); // reset
        g.record_tool_call("failed", "d".to_string());
        assert!(matches!(g.check(), HealthStatus::Healthy));
    }

    #[test]
    fn loop_pattern_trip_guard() {
        let mut g = SelfDriveHealthGuard::new();
        // 5 轮只有 2 种签名 → 触发循环模式检测
        g.record_tool_call("completed", "sig_a".to_string());
        g.record_tool_call("completed", "sig_b".to_string());
        g.record_tool_call("completed", "sig_a".to_string());
        g.record_tool_call("completed", "sig_b".to_string());
        g.record_tool_call("completed", "sig_a".to_string());
        assert!(matches!(g.check(), HealthStatus::Unhealthy(_)));
    }

    #[test]
    fn diverse_signatures_stay_healthy() {
        let mut g = SelfDriveHealthGuard::new();
        g.record_tool_call("completed", "sig_a".to_string());
        g.record_tool_call("completed", "sig_b".to_string());
        g.record_tool_call("completed", "sig_c".to_string());
        g.record_tool_call("completed", "sig_d".to_string());
        g.record_tool_call("completed", "sig_e".to_string());
        assert!(matches!(g.check(), HealthStatus::Healthy));
    }

    #[test]
    fn tool_call_count_cap_trips() {
        let mut g = SelfDriveHealthGuard::new();
        g.max_tool_calls = 5;
        for i in 0..6 {
            g.record_tool_call("completed", format!("sig_{i}"));
        }
        assert!(matches!(g.check(), HealthStatus::Unhealthy(_)));
    }
}
