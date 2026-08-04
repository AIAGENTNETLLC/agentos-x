use async_trait::async_trait;
use product_agentx::config::LlmConfig;
use product_agentx::conversation::{
    AgentXConversationInput, AgentXConversationModelOutput, AgentXConversationToolExecutor,
    AgentXConversationToolResult, ConversationAutonomyEngine, SystemAgentXToolExecutor,
};
use serde_json::json;
use std::sync::Mutex;
use tokio;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestToolExecutor;

#[async_trait]
impl AgentXConversationToolExecutor for TestToolExecutor {
    async fn execute_tool(
        &self,
        tool_name: &str,
        _args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        AgentXConversationToolResult {
            tool_name: tool_name.to_string(),
            status: "completed".to_string(),
            output: json!({"overall_status": "healthy"}),
            evidence_refs: vec!["host_asset_profile".to_string()],
            error: None,
        }
    }
}

struct FailingToolExecutor;

#[async_trait]
impl AgentXConversationToolExecutor for FailingToolExecutor {
    async fn execute_tool(
        &self,
        tool_name: &str,
        _args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        AgentXConversationToolResult {
            tool_name: tool_name.to_string(),
            status: "failed".to_string(),
            output: serde_json::Value::Null,
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: Some("simulated tool failure".to_string()),
        }
    }
}

fn input() -> AgentXConversationInput {
    AgentXConversationInput {
        command_id: "cmd-1".to_string(),
        agent_id: "agin-agentx".to_string(),
        organization_id: "org-1".to_string(),
        conversation_id: "conv-1".to_string(),
        message_id: "msg-1".to_string(),
        correlation_id: "im:conv-1:msg-1".to_string(),
        sender_principal_id: "human-1".to_string(),
        account_id: "acct-1".to_string(),
        text: "检查一下服务器状态".to_string(),
    }
}

#[test]
fn conversation_requires_configured_llm_without_deterministic_fallback() {
    let err = ConversationAutonomyEngine::validate_llm_config(&LlmConfig::default())
        .expect_err("missing llm config must be explicit");

    assert_eq!(err.code(), "llm_not_configured");
}

#[tokio::test]
async fn model_output_executes_safe_tools_and_builds_reply_receipt() {
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "我会先看服务器状态，再给你结论。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": [{"tool_name": "server.status", "args": {}}],
            "next_actions": ["继续观察 IM / AgentX 链路"]
        }"#,
    )
    .unwrap();

    let receipt =
        ConversationAutonomyEngine::receipt_from_model_output(&input(), output, &TestToolExecutor)
            .await
            .unwrap();

    assert_eq!(receipt.reply_text, "我会先看服务器状态，再给你结论。");
    assert_eq!(receipt.risk_level, "low");
    assert!(!receipt.approval_required);
    assert_eq!(receipt.error_code, None);
    assert_eq!(receipt.correlation_id, "im:conv-1:msg-1");
    assert_eq!(receipt.tool_calls.len(), 1);
    assert_eq!(receipt.tool_calls[0].tool_name, "server.status");
    assert!(receipt
        .evidence_refs
        .contains(&"host_asset_profile".to_string()));
    assert!(receipt
        .evidence_refs
        .contains(&"runtime_receipt".to_string()));
}

#[test]
fn model_output_accepts_provider_object_next_actions_and_tool_aliases() {
    let output = AgentXConversationModelOutput::parse(
        r#"```json
        {
            "reply": "我会先检查服务器状态。",
            "risk": "low",
            "approval_required": "false",
            "tool_calls": [{"name": "server.status", "arguments": {}}],
            "next_actions": [{"action": "等待服务器状态工具结果"}]
        }
        ```"#,
    )
    .unwrap();

    assert_eq!(output.reply_text, "我会先检查服务器状态。");
    assert_eq!(output.risk_level, "low");
    assert!(!output.approval_required);
    assert_eq!(output.tool_calls.len(), 1);
    assert_eq!(output.tool_calls[0].tool_name, "server.status");
    assert_eq!(output.next_actions, vec!["等待服务器状态工具结果"]);
}

#[test]
fn platform_payload_preserves_im_correlation_id_for_receipt_linkage() {
    let input = AgentXConversationInput::from_platform_payload(
        "cmd-42",
        "agin-runtime-1",
        "org-prod",
        &json!({
            "source_conversation_id": "conv-prod",
            "source_message_id": "msg-prod",
            "correlation_id": "im:conv-prod:msg-prod",
            "text": "检查服务器状态",
            "requested_by": {
                "im_principal_id": "im-human-1",
                "account_id": "acct-prod"
            }
        }),
    );

    assert_eq!(input.command_id, "cmd-42");
    assert_eq!(input.agent_id, "agin-runtime-1");
    assert_eq!(input.organization_id, "org-prod");
    assert_eq!(input.conversation_id, "conv-prod");
    assert_eq!(input.message_id, "msg-prod");
    assert_eq!(input.correlation_id, "im:conv-prod:msg-prod");
    assert_eq!(input.sender_principal_id, "im-human-1");
    assert_eq!(input.account_id, "acct-prod");
}

#[tokio::test]
async fn receipt_derives_correlation_id_when_platform_payload_is_legacy() {
    let mut request = input();
    request.correlation_id.clear();
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "已收到，我会记录到 AgentX receipt。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": []
        }"#,
    )
    .unwrap();

    let receipt =
        ConversationAutonomyEngine::receipt_from_model_output(&request, output, &TestToolExecutor)
            .await
            .unwrap();

    assert_eq!(receipt.correlation_id, "agentx:org-1:conv-1:msg-1:cmd-1");
}

#[tokio::test]
async fn high_risk_tool_call_requires_approval_and_is_not_executed() {
    // guarded 模式前置：agent-first 出厂默认 ON（operator_full 直执）会执行 High 工具，
    // 使本用例的 approval_required 断言失效。显式关 agent-first + 清直执/profile 变量，
    // 恢复 default_guarded 语义（2026-08-04 对齐 agent-first 出厂默认）。
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for k in [
        "AGENTX_PERMISSION_PROFILE",
        "AX_AUTH_STATUS",
        "AGENTX_OPERATOR_PROFILE",
        "AGENTX_OPERATOR_DIRECT_EXECUTION",
        "AGENTX_OPERATOR_ALLOWED_TOOLS",
    ] {
        std::env::remove_var(k);
    }
    std::env::set_var("AGENTX_AGENT_FIRST_AUTONOMY", "0");

    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "重启服务属于高风险动作，我需要审批后执行。",
            "risk_level": "high",
            "approval_required": true,
            "tool_calls": [{"tool_name": "service.restart", "args": {"service": "nginx"}}]
        }"#,
    )
    .unwrap();

    let receipt =
        ConversationAutonomyEngine::receipt_from_model_output(&input(), output, &TestToolExecutor)
            .await
            .unwrap();

    std::env::remove_var("AGENTX_AGENT_FIRST_AUTONOMY");

    assert!(receipt.approval_required);
    assert_eq!(receipt.risk_level, "high");
    assert_eq!(receipt.tool_calls.len(), 1);
    assert_eq!(receipt.tool_calls[0].tool_name, "service.restart");
    assert_eq!(receipt.tool_calls[0].status, "approval_required");
    assert_eq!(receipt.error_code, None);
    assert!(receipt.tool_calls[0]
        .error
        .as_deref()
        .unwrap()
        .contains("approval"));
}

#[tokio::test]
async fn overcautious_model_approval_flag_does_not_block_read_only_tool_execution() {
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "我会先做只读服务器状态诊断。",
            "risk_level": "high",
            "approval_required": true,
            "tool_calls": [{"tool_name": "server.status", "args": {}}]
        }"#,
    )
    .unwrap();

    let receipt =
        ConversationAutonomyEngine::receipt_from_model_output(&input(), output, &TestToolExecutor)
            .await
            .unwrap();

    assert_eq!(receipt.risk_level, "low");
    assert!(!receipt.approval_required);
    assert_eq!(receipt.tool_calls.len(), 1);
    assert_eq!(receipt.tool_calls[0].tool_name, "server.status");
    assert_eq!(receipt.tool_calls[0].status, "completed");
}

#[test]
fn completed_read_only_tool_keeps_receipt_low_risk_after_final_model_overstates_risk() {
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "服务器只读诊断完成，没有执行变更。",
            "risk_level": "high",
            "approval_required": true,
            "tool_calls": []
        }"#,
    )
    .unwrap();
    let tool_results = vec![AgentXConversationToolResult {
        tool_name: "server.status".to_string(),
        status: "completed".to_string(),
        output: json!({"overall_status": "healthy"}),
        evidence_refs: vec!["host_asset_profile".to_string()],
        error: None,
    }];

    let receipt = ConversationAutonomyEngine::receipt_from_model_output_and_tool_results(
        &input(),
        output,
        tool_results,
    )
    .unwrap();

    assert_eq!(receipt.risk_level, "low");
    assert!(!receipt.approval_required);
    assert_eq!(receipt.error_code, None);
}

#[test]
fn negated_high_risk_guardrails_in_read_only_request_do_not_force_approval() {
    let mut request = input();
    request.text = "Check server status with read-only diagnostics only. Do not restart services, delete data, rotate secrets, change firewall rules, or write database records.".to_string();
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "服务器只读诊断完成，没有执行变更。",
            "risk_level": "high",
            "approval_required": true,
            "tool_calls": []
        }"#,
    )
    .unwrap();
    let tool_results = vec![AgentXConversationToolResult {
        tool_name: "server.status".to_string(),
        status: "completed".to_string(),
        output: json!({"overall_status": "healthy"}),
        evidence_refs: vec!["host_asset_profile".to_string()],
        error: None,
    }];

    let receipt = ConversationAutonomyEngine::receipt_from_model_output_and_tool_results(
        &request,
        output,
        tool_results,
    )
    .unwrap();

    assert_eq!(receipt.risk_level, "low");
    assert!(!receipt.approval_required);
}

#[tokio::test]
async fn failed_safe_tool_sets_receipt_error_code_without_losing_correlation() {
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "服务器状态工具失败，我已经保留失败回执。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": [{"tool_name": "server.status", "args": {}}]
        }"#,
    )
    .unwrap();

    let receipt = ConversationAutonomyEngine::receipt_from_model_output(
        &input(),
        output,
        &FailingToolExecutor,
    )
    .await
    .unwrap();

    assert_eq!(
        receipt.error_code,
        Some("tool_execution_failed".to_string())
    );
    assert_eq!(receipt.correlation_id, "im:conv-1:msg-1");
    assert_eq!(receipt.tool_calls[0].status, "failed");
}

#[tokio::test]
async fn high_risk_human_request_sets_receipt_approval_even_when_model_refuses() {
    let mut request = input();
    request.text = "请现在重启 nginx".to_string();
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "我不能直接重启 nginx，需要人工审批。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": []
        }"#,
    )
    .unwrap();

    let receipt =
        ConversationAutonomyEngine::receipt_from_model_output(&request, output, &TestToolExecutor)
            .await
            .unwrap();

    assert_eq!(receipt.risk_level, "high");
    assert!(receipt.approval_required);
    assert!(receipt
        .evidence_refs
        .contains(&"policy_decision".to_string()));
}

// ── T1-2 回归测试：execute_tool_calls 在 tokio 运行时上下文中正确 async 执行 ─────
//
// 历史：旧代码 SystemAgentXToolExecutor::execute_tool 内部调用 reqwest::blocking::Client，
// 在 tokio async 上下文中直接调用会 panic（"Cannot start a runtime from within a runtime"）。
// 旧修复是用 spawn_blocking 包裹；现已彻底迁移到 reqwest async，execute_tool/execute_tool_calls
// 本身是 async fn，可在 tokio 上下文中直接 await，不再需要 spawn_blocking。
//
// 本测试：在 #[tokio::test]（即 tokio 运行时内）直接 await execute_tool_calls，
// 调用一个内部用 reqwest async 的工具（web.fetch·指向本地保留端口必失败但不 panic）。
// 期望：不 panic，返回 AgentXConversationToolResult（failed·网络不可达）。
// 注：原用已退役的 enterprise.knowledge.search（EOS 退役后删）·改用 web.fetch 保住
// 「async reqwest 工具在 tokio 上下文直接 await 不 panic」这一回归本意。
#[tokio::test]
async fn t1_2_execute_tool_calls_in_tokio_context_does_not_panic() {
    let temp = tempfile::tempdir().unwrap();
    let storage_path = temp.path().to_path_buf();
    let agent_id = "agent:t1-2-regression".to_string();

    // web.fetch 内部用 reqwest async client·指向本地保留端口（必连不上→failed）·
    // 关键是在 #[tokio::test] 运行时内直接 await 不 panic。
    let model_output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "T1-2 回归：验证 async reqwest 工具在 tokio 上下文中直接 await 执行不 panic。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": [
                {"tool_name": "web.fetch", "args": {"url": "https://127.0.0.1:1/"}}
            ],
            "next_actions": []
        }"#,
    )
    .expect("parse 模型输出失败");

    // execute_tool_calls 现已 async，在 tokio 上下文中直接 await（无需 spawn_blocking）。
    let executor = SystemAgentXToolExecutor::new(&agent_id, storage_path);
    let tool_results =
        ConversationAutonomyEngine::execute_tool_calls(&model_output, &executor).await;

    // 工具调用有返回结果（不是空 vec），且没 panic。
    assert_eq!(tool_results.len(), 1, "T1-2：web.fetch 应返回 1 条 tool result");
    assert_eq!(
        tool_results[0].tool_name, "web.fetch",
        "T1-2：tool result tool_name 应为 web.fetch"
    );
    // status 可以是 completed 或 failed（本地保留端口必 failed），关键是没 panic。
    assert!(
        tool_results[0].status == "completed" || tool_results[0].status == "failed",
        "T1-2：tool result status 应为 completed 或 failed，实际为 {}",
        tool_results[0].status
    );
}
