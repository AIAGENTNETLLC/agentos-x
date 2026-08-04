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
