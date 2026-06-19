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
