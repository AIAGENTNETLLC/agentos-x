use async_trait::async_trait;
use product_agentx::config::LlmConfig;
use product_agentx::conversation::{
    AgentXConversationInput, AgentXConversationModelOutput, AgentXConversationToolExecutor,
    AgentXConversationToolResult, ConversationAutonomyEngine, SystemAgentXToolExecutor,
};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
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

#[tokio::test]
async fn enterprise_os_read_only_tools_cover_knowledge_business_and_workflow() {
    let _guard = ENV_LOCK.lock().unwrap();
    let (base_url, requests, handle) = start_enterprise_os_mock(3);
    // 规范名 ROOT_EOS_URL（弃用别名 AGENTX_ENTERPRISE_OS_BASE_URL）。
    std::env::set_var("ROOT_EOS_URL", &base_url);
    std::env::set_var("AX_ORG_ID", "org-1");
    std::env::set_var("AX_AUTH_KEY", "test-key");
    std::env::set_var("AX_AUTH_TOKEN", "test-secret");
    let temp = tempfile::tempdir().unwrap();
    let executor = SystemAgentXToolExecutor::new("agent-1", temp.path().to_path_buf());
    let output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "我会同时读取知识库、业务对象和审批流程状态。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": [
                {"tool_name": "enterprise.knowledge.search", "args": {"query": "Runtime 异常", "limit": 3}},
                {"tool_name": "enterprise.business.search", "args": {"query": "Runtime 异常"}},
                {"tool_name": "enterprise.workflow.approvals.summary", "args": {"status": "pending", "limit": 2}}
            ],
            "next_actions": ["把知识命中、业务对象和审批点合并回 IM receipt"]
        }"#,
    )
    .unwrap();

    let receipt =
        ConversationAutonomyEngine::receipt_from_model_output(&input(), output, &executor)
            .await
            .unwrap();

    handle.join().unwrap();
    std::env::remove_var("ROOT_EOS_URL");
    std::env::remove_var("AX_ORG_ID");
    std::env::remove_var("AX_AUTH_KEY");
    std::env::remove_var("AX_AUTH_TOKEN");
    assert_eq!(receipt.risk_level, "low");
    assert!(!receipt.approval_required);
    assert_eq!(receipt.error_code, None);
    assert_eq!(receipt.tool_calls.len(), 3);
    assert!(receipt
        .evidence_refs
        .contains(&"enterprise_knowledge_search".to_string()));
    assert!(receipt
        .evidence_refs
        .contains(&"enterprise_business_search".to_string()));
    assert!(receipt
        .evidence_refs
        .contains(&"enterprise_workflow_approval_read_model".to_string()));
    assert!(receipt
        .evidence_refs
        .contains(&"enterprise_os_permission_audit".to_string()));
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for request in requests.iter() {
        let lowered = request.to_ascii_lowercase();
        // canonical 命名（kernel_contracts::headers::PRINCIPAL_ID = "x-agentnet-principal-id"·
        // 与 x-agentnet-* 家族一致·org_no/canonical 改名后真值）。
        assert!(lowered.contains("x-agentnet-principal-id: agent-1"));
        assert!(lowered.contains("x-agentnet-principal-type: agent"));
        assert!(lowered.contains("x-agentnet-org-no: org-1"));
        assert!(lowered.contains("x-agentnet-api-key: test-key"));
        assert!(lowered.contains("x-agentnet-signature:"));
    }
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /api/v1/knowledge/search")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /api/v1/search")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /api/v1/approvals")));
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

fn start_enterprise_os_mock(
    expected_requests: usize,
) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while captured.lock().unwrap().len() < expected_requests && Instant::now() < deadline {
            let Ok((mut stream, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(10));
                continue;
            };
            let request = read_http_request(&mut stream);
            let body = if request.starts_with("GET /api/v1/knowledge/search") {
                json!({
                    "results": [{"id": "article-1", "title": "Runtime 异常处理手册"}],
                    "total": 1
                })
            } else if request.starts_with("GET /api/v1/search") {
                json!({
                    "items": [{"resource_type": "runtime_receipt", "title": "Runtime 异常回执"}],
                    "total": 1
                })
            } else if request.starts_with("GET /api/v1/approvals") {
                json!({
                    "items": [{"id": "approval-1", "title": "Runtime 高风险动作审批", "status": "pending"}],
                    "total": 1,
                    "limit": 2,
                    "offset": 0
                })
            } else {
                json!({"error": "unexpected path"})
            };
            captured.lock().unwrap().push(request);
            write_json_response(&mut stream, &body);
        }
    });
    (base_url, requests, handle)
}

fn read_http_request(stream: &mut TcpStream) -> String {
    let mut buffer = [0u8; 8192];
    let n = stream.read(&mut buffer).unwrap();
    String::from_utf8_lossy(&buffer[..n]).to_string()
}

fn write_json_response(stream: &mut TcpStream, body: &serde_json::Value) {
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(response.as_bytes()).unwrap();
}

// ── T1-2 回归测试：execute_tool_calls 在 tokio 运行时上下文中正确 async 执行 ─────
//
// 历史：旧代码 SystemAgentXToolExecutor::execute_tool 内部调用 reqwest::blocking::Client，
// 在 tokio async 上下文中直接调用会 panic（"Cannot start a runtime from within a runtime"）。
// 旧修复是用 spawn_blocking 包裹；现已彻底迁移到 reqwest async，execute_tool/execute_tool_calls
// 本身是 async fn，可在 tokio 上下文中直接 await，不再需要 spawn_blocking。
//
// 本测试：在 #[tokio::test]（即 tokio 运行时内）直接 await execute_tool_calls，
// 调用 enterprise.knowledge.search（内部用 reqwest async）。
// 期望：不 panic，返回 AgentXConversationToolResult（completed 或 failed）。
#[tokio::test]
async fn t1_2_execute_tool_calls_in_tokio_context_does_not_panic() {
    // 启动 mock Enterprise OS endpoint（阻塞式 TCP，在独立 thread）。
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());

    // 用标准 thread（非 tokio）运行 mock server，处理 1 次请求后退出。
    let mock_handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf);
                    let body = json!({
                        "results": [{"id": "doc-1", "title": "AgentX runtime doc"}],
                        "total": 1
                    })
                    .to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(response.as_bytes());
                    return;
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
    });

    // 设置环境变量（enterprise.knowledge.search 需要）。
    // 使用 ENV_LOCK 避免与其他使用同名 env var 的测试并发干扰。
    let _env_guard = ENV_LOCK.lock().unwrap();
    // 规范名 ROOT_EOS_URL（弃用别名 AGENTX_ENTERPRISE_OS_BASE_URL）。
    std::env::set_var("ROOT_EOS_URL", &base_url);
    std::env::set_var("AX_ORG_ID", "org-t1-2");
    std::env::set_var("AX_AUTH_KEY", "test-key-t1-2");
    std::env::set_var("AX_AUTH_TOKEN", "test-secret-t1-2");

    let temp = tempfile::tempdir().unwrap();
    let storage_path = temp.path().to_path_buf();
    let agent_id = "agent:t1-2-regression".to_string();

    // 构造包含 enterprise.knowledge.search 调用的模型输出。
    let model_output = AgentXConversationModelOutput::parse(
        r#"{
            "reply_text": "T1-2 回归：验证 async 工具在 tokio 上下文中直接 await 执行不 panic。",
            "risk_level": "low",
            "approval_required": false,
            "tool_calls": [
                {"tool_name": "enterprise.knowledge.search", "args": {"query": "runtime test", "limit": 1}}
            ],
            "next_actions": []
        }"#,
    )
    .expect("parse 模型输出失败");

    // execute_tool_calls 现已 async，在 tokio 上下文中直接 await（无需 spawn_blocking）。
    let executor = SystemAgentXToolExecutor::new(&agent_id, storage_path);
    let tool_results =
        ConversationAutonomyEngine::execute_tool_calls(&model_output, &executor).await;

    // 清理环境变量（在 ENV_LOCK 持有期间清理）。
    std::env::remove_var("ROOT_EOS_URL");
    std::env::remove_var("AX_ORG_ID");
    std::env::remove_var("AX_AUTH_KEY");
    std::env::remove_var("AX_AUTH_TOKEN");
    drop(_env_guard); // 显式释放锁，让其他 env 测试继续

    mock_handle.join().unwrap();

    // 额外验证：工具调用有返回结果（不是空 vec）。
    assert_eq!(
        tool_results.len(),
        1,
        "T1-2：enterprise.knowledge.search 应返回 1 条 tool result"
    );
    // 工具名应匹配。
    assert_eq!(
        tool_results[0].tool_name, "enterprise.knowledge.search",
        "T1-2：tool result tool_name 应为 enterprise.knowledge.search"
    );
    // status 可以是 completed 或 failed（取决于 mock 响应是否可解析）。
    assert!(
        tool_results[0].status == "completed" || tool_results[0].status == "failed",
        "T1-2：tool result status 应为 completed 或 failed，实际为 {}",
        tool_results[0].status
    );
}
