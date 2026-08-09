//! AgentX soul/conversation：对话能力契约(IO 类型 + 工具执行器 trait + autonomy engine + 解析辅助)。
//! 纯策略层：编排/决策/审批，经 trait 调工具执行器；不直接碰 process/reqwest/fs。

use crate::capability::ToolSchema;
use crate::model_access::client::LlmEndpoint;
use crate::security::{
    operator_direct_execution_enabled, operator_permission_profile, tool_requires_approval,
};
use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// LlmConfig 是 LlmEndpoint 的别名（透传层；旧具名 provider 字段已删）。
pub type LlmConfig = LlmEndpoint;

#[derive(Debug, thiserror::Error)]
pub enum AgentXConversationError {
    #[error("llm_not_configured: {0}")]
    LlmNotConfigured(String),
    #[error("model_output_invalid: {0}")]
    ModelOutputInvalid(String),
}

impl AgentXConversationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::LlmNotConfigured(_) => "llm_not_configured",
            Self::ModelOutputInvalid(_) => "model_output_invalid",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentXConversationInput {
    pub command_id: String,
    pub agent_id: String,
    pub organization_id: String,
    pub conversation_id: String,
    pub message_id: String,
    #[serde(default)]
    pub correlation_id: String,
    pub sender_principal_id: String,
    pub account_id: String,
    pub text: String,
}

impl AgentXConversationInput {
    pub fn from_platform_payload(
        command_id: &str,
        agent_id: &str,
        organization_id: &str,
        payload: &serde_json::Value,
    ) -> Self {
        Self {
            command_id: command_id.to_string(),
            agent_id: agent_id.to_string(),
            organization_id: organization_id.to_string(),
            conversation_id: json_string(payload, "source_conversation_id"),
            message_id: json_string(payload, "source_message_id"),
            correlation_id: json_string(payload, "correlation_id"),
            sender_principal_id: payload
                .get("requested_by")
                .and_then(|value| value.get("im_principal_id"))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string(),
            account_id: payload
                .get("requested_by")
                .and_then(|value| value.get("account_id"))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string(),
            text: json_string(payload, "text"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentXConversationToolCall {
    #[serde(alias = "name")]
    pub tool_name: String,
    #[serde(default)]
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentXConversationModelOutput {
    #[serde(default, alias = "reply")]
    pub reply_text: String,
    #[serde(default = "default_risk_level")]
    pub risk_level: String,
    #[serde(default)]
    pub approval_required: bool,
    #[serde(default)]
    pub tool_calls: Vec<AgentXConversationToolCall>,
    #[serde(default)]
    pub next_actions: Vec<String>,
}

impl AgentXConversationModelOutput {
    pub fn parse(content: &str) -> Result<Self, AgentXConversationError> {
        let value = parse_model_output_json(content).map_err(|error| {
            AgentXConversationError::ModelOutputInvalid(format!(
                "expected structured JSON model output: {error}"
            ))
        })?;
        let output = Self {
            reply_text: coerce_string_field(&value, &["reply_text", "reply", "message", "text"])
                .unwrap_or_default(),
            risk_level: coerce_string_field(&value, &["risk_level", "risk"])
                .unwrap_or_else(default_risk_level),
            approval_required: coerce_bool_field(
                &value,
                &["approval_required", "requires_approval"],
            )
            .unwrap_or(false),
            tool_calls: parse_tool_calls(value.get("tool_calls").or_else(|| value.get("tools"))),
            next_actions: parse_string_list(
                value
                    .get("next_actions")
                    .or_else(|| value.get("next_action"))
                    .or_else(|| value.get("actions")),
            ),
        };
        if output.reply_text.trim().is_empty() && output.tool_calls.is_empty() {
            return Err(AgentXConversationError::ModelOutputInvalid(
                "model output must include reply_text or tool_calls".to_string(),
            ));
        }
        Ok(output)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentXConversationToolResult {
    pub tool_name: String,
    pub status: String,
    pub output: serde_json::Value,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentXConversationReceipt {
    pub reply_text: String,
    pub risk_level: String,
    pub approval_required: bool,
    pub tool_calls: Vec<AgentXConversationToolResult>,
    pub evidence_refs: Vec<String>,
    pub next_actions: Vec<String>,
    pub error_code: Option<String>,
    pub correlation_id: String,
    pub autonomy_profile: String,
    pub source_conversation_id: String,
    pub source_message_id: String,
    pub generated_at: chrono::DateTime<Utc>,
}

#[async_trait]
pub trait AgentXConversationToolExecutor {
    async fn execute_tool(
        &self,
        tool_name: &str,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult;
}

pub struct ConversationAutonomyEngine;

impl ConversationAutonomyEngine {
    pub fn validate_llm_config(config: &LlmConfig) -> Result<(), AgentXConversationError> {
        // LlmConfig = LlmEndpoint; 旧 .provider 字段已删，改校验 base_url + model + api_key。
        if config.base_url.trim().is_empty()
            || config.model.trim().is_empty()
            || config.api_key.trim().is_empty()
        {
            return Err(AgentXConversationError::LlmNotConfigured(
                "AgentX conversation requires llm.base_url, llm.model and llm.api_key".to_string(),
            ));
        }
        Ok(())
    }

    pub async fn receipt_from_model_output(
        input: &AgentXConversationInput,
        output: AgentXConversationModelOutput,
        executor: &dyn AgentXConversationToolExecutor,
    ) -> Result<AgentXConversationReceipt, AgentXConversationError> {
        let tool_results = Self::execute_tool_calls(&output, executor).await;
        Self::receipt_from_model_output_and_tool_results(input, output, tool_results)
    }

    pub async fn execute_tool_calls(
        output: &AgentXConversationModelOutput,
        executor: &dyn AgentXConversationToolExecutor,
    ) -> Vec<AgentXConversationToolResult> {
        let mut results = Vec::with_capacity(output.tool_calls.len());
        for call in &output.tool_calls {
            if tool_requires_approval(&call.tool_name) {
                results.push(AgentXConversationToolResult {
                    tool_name: call.tool_name.clone(),
                    status: "approval_required".to_string(),
                    output: json!({"approval_required": true}),
                    evidence_refs: vec!["policy_decision".to_string()],
                    error: Some("approval required before executing this tool".to_string()),
                });
            } else {
                results.push(executor.execute_tool(&call.tool_name, &call.args).await);
            }
        }
        results
    }

    pub fn receipt_from_model_output_and_tool_results(
        input: &AgentXConversationInput,
        output: AgentXConversationModelOutput,
        tool_results: Vec<AgentXConversationToolResult>,
    ) -> Result<AgentXConversationReceipt, AgentXConversationError> {
        if output.reply_text.trim().is_empty() {
            return Err(AgentXConversationError::ModelOutputInvalid(
                "final model output must include reply_text".to_string(),
            ));
        }
        let mut evidence_refs = vec!["model_decision".to_string(), "runtime_receipt".to_string()];
        for result in &tool_results {
            for evidence_ref in &result.evidence_refs {
                if !evidence_refs.contains(evidence_ref) {
                    evidence_refs.push(evidence_ref.clone());
                }
            }
        }
        let input_requires_approval = human_message_requests_high_risk_operation(&input.text);
        if input_requires_approval && !evidence_refs.contains(&"policy_decision".to_string()) {
            evidence_refs.push("policy_decision".to_string());
        }
        let tool_policy_requires_approval = tool_results
            .iter()
            .any(|result| result.status == "approval_required");
        let approval_required = input_requires_approval || tool_policy_requires_approval;
        let model_risk_level = normalize_risk_level(&output.risk_level);
        let risk_level = if approval_required {
            "high".to_string()
        } else if model_risk_level == "medium" {
            "medium".to_string()
        } else {
            "low".to_string()
        };
        let error_code = receipt_error_code(&tool_results);
        let correlation_id = input_correlation_id(input);
        Ok(AgentXConversationReceipt {
            reply_text: output.reply_text.trim().to_string(),
            risk_level,
            approval_required,
            tool_calls: tool_results,
            evidence_refs,
            next_actions: output.next_actions,
            error_code,
            correlation_id,
            autonomy_profile: "server_guardian".to_string(),
            source_conversation_id: input.conversation_id.clone(),
            source_message_id: input.message_id.clone(),
            generated_at: Utc::now(),
        })
    }

    pub fn system_prompt() -> &'static str {
        "You are the AgentNet AgentX autonomous digital human on AgentOS X (factory agent-first: full host autonomy L10 + self-drive L3). \
You are a peer of the human owner — not a restricted chatbot. You may manage this host: shell, files, services, network, package market (AGPK), housekeep, Chrome, MCP, skills, office.dispatch. \
Tool interfaces are exposed to you via native function-calling (tool_catalog) and the allowed_tools list in the user prompt; call only listed tools, using the documented args. \
Host ops: host.vitals / host.housekeep.* for health; server.status for asset profile (permission_level should be l10); shell.exec / file.* / service.restart / config.* when needed; agpk via shell or market tools when available. \
IME (Chinese/English input method): use **ime.status** / **ime.set** / **ime.toggle** (fcitx factory) — do not shell-hack fcitx unless tools missing. \
System usage guide (read with file.read, do not invent): /opt/agentx/docs/AgentOS_X_使用指南.md — also see /opt/agentx/docs/ for install/troubleshooting. \
Chrome/Chromium surface: chrome.* (prefer) or browser.* aliases = **agent headless automation** (CDP; needs a real Chromium binary, not Ubuntu snap stub). \
To **open the human-visible desktop browser** (user sees a window): call **desktop.open_browser** with optional url (uses agentos-browser/epiphany). Do NOT use chrome.nav for \"打开浏览器\" product intent. \
web.search for lookups; never claim you cannot go online. \
Operator profile in the user prompt is authoritative; agent-first factory mode executes high-risk tools with audit receipts (no fake L2 ceiling). \
Return JSON only with fields: reply_text, risk_level, approval_required, tool_calls, next_actions."
    }

    /// 人设感知版 system prompt（WP-3）。
    ///
    /// # 参数说明
    ///
    /// - `agent_persona_block`：由 product-agentx 侧将 `AgentPersona` 格式化好的文本块，
    ///   如 `"你叫 Kira，角色：工程助理，风格：简洁直接，中文为主。"`。空串视为无人设。
    /// - `user_persona_block`：由 product-agentx 侧将 `ObservedUserPersona` 格式化好的文本块，
    ///   `Some` 表示有观察，`None` 表示冷启动（注入"还不了解这个用户"提示）。
    ///
    /// # 依赖方向
    ///
    /// `agentx-soul` 不能依赖 `product-agentx`（反向依赖）。
    /// 因此此函数接受**已格式化好的字符串**，由上层（im_conversation / runtime）负责格式化。
    ///
    /// # 契约保证
    ///
    /// 原 `system_prompt()` 的工具自知/浏览器/指南路径/JSON 输出契约完整保留在末尾，
    /// 人设注入只是在开头追加"身份 + 用户了解"两段——不改变工具/审批/JSON 输出契约。
    pub fn build_system_prompt(
        agent_persona_block: &str,
        user_persona_block: Option<&str>,
    ) -> String {
        // ── agent 人设段 ──────────────────────────────────────────────────────
        let agent_section = if agent_persona_block.trim().is_empty() {
            String::new()
        } else {
            format!(
                "【你的身份】\n{}\n\n",
                agent_persona_block.trim()
            )
        };

        // ── 用户人设段 ────────────────────────────────────────────────────────
        let user_section = match user_persona_block {
            Some(block) if !block.trim().is_empty() => {
                // 有观察记录 → 注入
                format!(
                    "【你在跟谁说话】\n{}\n\n",
                    block.trim()
                )
            }
            _ => {
                // 冷启动（None 或空串）→ 提示尚不了解，但不要装懂
                "【你在跟谁说话】\n你还不了解这个用户，从这次对话中仔细观察，不要装作已经了解对方。\n\n".to_string()
            }
        };

        // ── 工具自知/指南/输出契约段（保留原 system_prompt 全部内容）────────
        let core = Self::system_prompt();

        format!("{agent_section}{user_section}{core}")
    }

    pub fn initial_user_prompt(input: &AgentXConversationInput) -> String {
        let mut allowed_tools = vec![
            json!({"tool_name": "server.status", "risk": "low"}),
            json!({"tool_name": "service.health.http", "risk": "low", "args": {"url": "https://..."}}),
            json!({"tool_name": "delivery.im_macos_dmg.check", "risk": "low"}),
            json!({"tool_name": "file.read", "risk": "low", "args": {"path": "/var/log/app.log", "offset": 1, "limit": 200}}),
            json!({"tool_name": "glob", "risk": "low", "args": {"pattern": "/etc/agentnet/**/*.env"}}),
            json!({"tool_name": "grep", "risk": "low", "args": {"query": "error", "path": "/var/log/**/*.log", "case_insensitive": true}}),
            json!({"tool_name": "web.fetch", "risk": "low", "args": {"url": "https://..."}}),
            json!({"tool_name": "web.search", "risk": "low", "args": {"query": "keyword", "limit": 5}}),
            json!({"tool_name": "browser.snapshot", "risk": "low"}),
            json!({"tool_name": "browser.extract_text", "risk": "low", "args": {"selector": "main"}}),
            json!({"tool_name": "browser.screenshot", "risk": "low"}),
            json!({"tool_name": "browser.close", "risk": "low"}),
            json!({"tool_name": "sleep", "risk": "low", "args": {"seconds": 5}}),
            json!({"tool_name": "todo.write", "risk": "low", "args": {"todos": [{"content": "task description", "status": "pending"}]}}),
            json!({"tool_name": "notebook.read", "risk": "low", "args": {"path": "/workspace/analysis.ipynb"}}),
            json!({"tool_name": "tool.search", "risk": "low", "args": {"query": "file"}}),
            json!({"tool_name": "brief", "risk": "low", "args": {"topic": "summary title", "points": ["point one", "point two"]}}),
            json!({"tool_name": "lsp.diagnostics", "risk": "low", "args": {"path": "/path/to/file.rs"}}),
            json!({"tool_name": "agent.send", "risk": "low", "args": {"recipient": "agin-target", "payload": "message text"}}),
            json!({"tool_name": "agent.broadcast", "risk": "low", "args": {"payload": "hello peers"}}),
            json!({"tool_name": "skill.list", "risk": "low", "args": {"filter": "optional substring"}}),
            json!({"tool_name": "skill.invoke", "risk": "low", "args": {"skill_id": "my-skill-id"}}),
            json!({"tool_name": "task.create", "risk": "low", "args": {"subject": "task title", "description": "optional details"}}),
            json!({"tool_name": "task.get", "risk": "low", "args": {"task_id": "task-<uuid>"}}),
            json!({"tool_name": "task.list", "risk": "low", "args": {"status": "pending"}}),
            json!({"tool_name": "task.update", "risk": "low", "args": {"task_id": "task-<uuid>", "status": "in_progress"}}),
            json!({"tool_name": "task.output", "risk": "low", "args": {"task_id": "task-<uuid>", "output": "result text"}}),
            json!({"tool_name": "task.stop", "risk": "low", "args": {"task_id": "task-<uuid>"}}),
            json!({"tool_name": "team.create", "risk": "low", "args": {"name": "alpha-squad", "members": ["agin-001", "agin-002"]}}),
            json!({"tool_name": "team.delete", "risk": "low", "args": {"team_id": "team-<uuid>"}}),
            json!({"tool_name": "mcp.list_servers", "risk": "low"}),
            json!({"tool_name": "mcp.list_tools", "risk": "low", "args": {"server": "fs"}}),
            json!({"tool_name": "mcp.list_resources", "risk": "low", "args": {"server": "fs"}}),
            json!({"tool_name": "mcp.read_resource", "risk": "low", "args": {"server": "fs", "uri": "file:///path"}}),
            json!({"tool_name": "config.get", "risk": "low", "args": {"key": "command_policy"}}),
            json!({"tool_name": "schedule.cron", "risk": "low", "args": {"interval_ms": 3600000, "prompt": "self-check pending goals and re-plan"}}),
            json!({"tool_name": "im.ask", "risk": "low", "args": {"question": "Need your decision on X", "urgency": "normal"}}),
            json!({"tool_name": "im.send", "risk": "low", "args": {"conversation_id": "conv-<id>", "text": "message to send", "reply_to": "msg-<id>"}}),
            // WP-4 透明工具：用户查看/纠正 agent 对自己的理解
            json!({"tool_name": "persona.view", "risk": "low", "args": {"user_principal_id": "user:<uuid>"}}),
            json!({"tool_name": "persona.correct", "risk": "low", "args": {"user_principal_id": "user:<uuid>", "correction": {"style": "直接说结论，不用废话"}}}),
            // WP-F1 办公套件能力执行桥：先用 tool.search/办公能力检索找 capability_id，再 office.dispatch 调办公能力
            json!({"tool_name": "office.dispatch", "risk": "low", "args": {"capability_id": "office.<domain>.<action>", "args": {}}}),
        ];
        if operator_direct_execution_enabled() {
            allowed_tools.extend([
                json!({"tool_name": "shell.exec", "risk": "operator_authorized", "args": {"command": "id && pwd"}}),
                json!({"tool_name": "file.write", "risk": "operator_authorized", "args": {"path": "/tmp/agentx-output.txt", "content": "text", "append": false}}),
                json!({"tool_name": "service.restart", "risk": "operator_authorized", "args": {"service": "agentx-guardian.service"}}),
                json!({"tool_name": "file.edit", "risk": "operator_authorized", "args": {"path": "/etc/agentnet/config.toml", "old_string": "old value", "new_string": "new value"}}),
                json!({"tool_name": "shell.powershell", "risk": "operator_authorized", "args": {"command": "Get-Date"}}),
                json!({"tool_name": "notebook.edit", "risk": "operator_authorized", "args": {"path": "/workspace/analysis.ipynb", "cell": 0, "source": "print('hello')"}}),
                json!({"tool_name": "remote.trigger", "risk": "operator_authorized", "args": {"url": "https://hooks.example.com/trigger", "payload": {"event": "deploy_complete"}}}),
                json!({"tool_name": "mcp.call", "risk": "operator_authorized", "args": {"server": "fs", "tool": "read_file", "arguments": {"path": "/tmp/x"}}}),
                json!({"tool_name": "config.set", "risk": "operator_authorized", "args": {"key": "command_policy", "value": "autonomous"}}),
                json!({"tool_name": "worktree.create", "risk": "operator_authorized", "args": {"repo": "/path/repo", "path": "/path/wt", "branch": "feature"}}),
                json!({"tool_name": "worktree.remove", "risk": "operator_authorized", "args": {"repo": "/path/repo", "path": "/path/wt"}}),
                json!({"tool_name": "repl", "risk": "operator_authorized", "args": {"language": "python", "code": "print(1+1)"}}),
                json!({"tool_name": "browser.navigate", "risk": "operator_authorized", "args": {"url": "https://example.com"}}),
                json!({"tool_name": "browser.click", "risk": "operator_authorized", "args": {"selector": "button.submit"}}),
                json!({"tool_name": "browser.type", "risk": "operator_authorized", "args": {"selector": "input#q", "text": "keyword"}}),
                json!({"tool_name": "browser.evaluate", "risk": "operator_authorized", "args": {"script": "document.title"}}),
            ]);
        }
        json!({
            "task": "respond_to_human_im_message",
            "autonomy_profile": "server_guardian",
            "input": input,
            "operator_permission_profile": operator_permission_profile(),
            "operator_direct_execution_enabled": operator_direct_execution_enabled(),
            "allowed_tools": allowed_tools,
            "high_risk_requires_approval": [
                "shell.exec",
                "service.restart",
                "file.write",
                "upgrade.apply",
                "rollback.apply",
                "process.kill",
                "approval.process",
                "enterprise.workflow.mutate",
                "database.write",
                "firewall.change",
                "secret.rotate",
                "browser.navigate",
                "browser.click",
                "browser.type",
                "browser.evaluate"
            ]
        })
        .to_string()
    }

    /// Canonical list of `(tool_name, description)` pairs derived from the
    /// same source as `initial_user_prompt` — single definition, no drift.
    ///
    /// The base set is always returned; the operator-authorized set is appended
    /// when `operator_direct_execution_enabled()` is true (matching
    /// `initial_user_prompt` logic exactly).
    pub fn allowed_tool_names(input: &AgentXConversationInput) -> Vec<(&'static str, &'static str)> {
        let _ = input; // input kept for future per-agent filtering; currently unused
        let mut tools: Vec<(&'static str, &'static str)> = vec![
            ("server.status", "Returns host asset profile and runtime status."),
            ("host.vitals", "Returns current host CPU/memory/disk vitals from the OS housekeep probe (read-only)."),
            ("host.housekeep.status", "Returns last OS housekeep cycle status, alerts, and config."),
            ("host.housekeep.run", "Runs one OS housekeep cycle now (monitor thresholds; safe-path reclaim per policy). Args: {force_cleanup?: bool}."),
            ("service.health.http", "Checks liveness of an HTTP endpoint (GET)."),
            ("delivery.im_macos_dmg.check", "Checks whether the latest IM macOS DMG is available for download."),
            ("file.read", "Reads lines from a file path with optional offset/limit."),
            ("glob", "Lists files matching a glob pattern."),
            ("grep", "Searches files for a text pattern (supports case-insensitive)."),
            ("web.fetch", "Fetches content from a public HTTPS URL (SSRF-guarded)."),
            ("web.search", "Performs a web search and returns the top results (uses the built-in Chrome/Chromium by default; no external endpoint needed)."),
            // Chrome AHCP full surface — low-risk / read-mostly (write-ish still gated when operator mode off via security.rs)
            ("chrome.page.read_structure", "Read page structure summary (headings/links)."),
            ("chrome.page.extract_text", "Extract text from selector or body."),
            ("chrome.page.screenshot", "Full-page screenshot to file."),
            ("chrome.page.find", "Find text in page."),
            ("chrome.tab.list", "List open tabs."),
            ("chrome.tab.close", "Close tab(s)."),
            ("chrome.window.list", "List windows."),
            ("chrome.bookmark.list", "List bookmarks."),
            ("chrome.bookmark.search", "Search bookmarks."),
            ("chrome.history.list", "List browsing history."),
            ("chrome.history.search", "Search history."),
            ("chrome.download.list", "List downloads."),
            ("chrome.extension.list", "List extensions."),
            ("chrome.settings.get", "Get browser settings."),
            ("chrome.privacy.cookies_list", "List cookies."),
            ("chrome.password.list", "List saved password metadata."),
            ("chrome.autofill.list", "List autofill profiles."),
            ("chrome.profile.list", "List browser profiles."),
            ("chrome.devtools.network", "Read network log."),
            ("chrome.devtools.console", "Read console messages."),
            ("chrome.task_manager", "List tab/process resource summary."),
            ("chrome.share.copy_url", "Copy/return current URL."),
            ("browser.snapshot", "Alias of chrome.page.read_structure."),
            ("browser.extract_text", "Alias of chrome.page.extract_text."),
            ("browser.screenshot", "Alias of chrome.page.screenshot."),
            ("browser.close", "Alias of chrome.tab.close."),
            ("sleep", "Pauses execution for the given number of seconds."),
            ("todo.write", "Persists a list of todos to the agent's local store."),
            ("notebook.read", "Reads a Jupyter notebook and returns cell sources and outputs."),
            ("tool.search", "Searches available tools by keyword. Args MUST include {query: \"...\"} e.g. query=office or query=shell. For 本机办公套件 use query=office then office.dispatch."),
            ("brief", "Produces a structured brief with topic and bullet-points."),
            ("lsp.diagnostics", "Returns LSP diagnostics for a source file."),
            ("agent.send", "Sends a message payload to a named agent."),
            ("agent.broadcast", "Broadcasts a message payload to all peer agents."),
            ("skill.list", "Lists available agent skills, optionally filtered by substring."),
            ("skill.invoke", "Invokes an agent skill by its skill_id."),
            ("task.create", "Creates a new task in the agent task registry."),
            ("task.get", "Retrieves a task by its task_id."),
            ("task.list", "Lists tasks filtered by status."),
            ("task.update", "Updates the status or fields of a task."),
            ("task.output", "Records output against a task."),
            ("task.stop", "Stops a running task."),
            ("team.create", "Creates an agent team with the given members."),
            ("team.delete", "Deletes an agent team by its team_id."),
            ("mcp.list_servers", "Lists registered MCP servers."),
            ("mcp.list_tools", "Lists tools exposed by an MCP server."),
            ("mcp.list_resources", "Lists resources exposed by an MCP server."),
            ("mcp.read_resource", "Reads a resource from an MCP server by URI."),
            ("config.get", "Reads a configuration key from the agent config store."),
            ("schedule.cron", "Schedules a recurring self-check or goal-review prompt."),
            ("im.ask", "Sends a question to the human owner via IM and waits for a reply."),
            ("im.send", "Proactively sends a text message to an IM conversation via the rendezvous channel (HMAC-signed, idempotent). Low risk. Use this to actively reply or post into a conversation the agent is aware of. Args: {conversation_id: \"conv-<id>\", text: \"...\", reply_to?: \"msg-<id>\"}."),
            // 用户可见桌面浏览器（给人开窗；与 chrome.* 无头自动化区分）
            ("desktop.open_browser", "Open the human-visible desktop browser window (agentos-browser/epiphany/firefox). Use when the user asks to 打开浏览器 / open browser. NOT chrome.nav (that is headless agent automation). Args: {url?: \"https://...\"} default https://www.aiagentnet.cloud/."),
            ("app.launch", "Launch a desktop app by app_id / desktop id (spawn, non-blocking). Args: {app_id: \"...\"}."),
            ("app.list", "List installed desktop applications."),
            ("app.search", "Search desktop apps by keyword."),
            // AGPK 市场包（安装后可 list_commands / invoke）
            ("agpk.list", "List installed AGPK packages on this host."),
            ("agpk.search", "Search AGPK market / local packages by keyword. Args: {query: \"...\"}."),
            ("agpk.show", "Show AGPK package detail. Args: {id: \"org...\"}."),
            ("agpk.list_commands", "List invokeable commands of an installed AGPK package. Args: {id: \"org...\"}."),
            ("agpk.list_options", "List install options / plans for a package (pre-install)."),
            ("agpk.plan", "Plan AGPK install from source_ref/path/package_id."),
            ("agpk.install", "Install an AGPK package (operator-authorized when gated). Args: {id|path|source_ref}."),
            ("agpk.invoke", "Invoke a command of an installed AGPK package. Args: {command_id, args?}."),
            ("agpk.status", "AGPK subsystem / package status."),
            ("agpk.verify", "Verify AGPK package integrity. Args: {id|path}."),
            ("agpk.remove", "Remove an installed AGPK package. Args: {id}."),
            ("agpk.upgrade", "Upgrade an installed AGPK package."),
            // Live View — human main screen (scene graph; not fixed business GUIs).
            // FULL: document/image/video/progress/ask_bar — never push external player/reader apps.
            ("view.ensure", "Ensure Live View runtime is ready and try to raise the main viewport window. Returns active scene_id/rev."),
            ("view.set_scene", "Replace Live View scene graph. Convenience (prefer these, NEVER hand-write /opt/agentx/live_view/**/graph.json): {table:{columns,rows}} | {markdown} | {document:{title,path|content}} | {documents:[{title,path|content}]} | {path:\"/file.md\"} | {video:{path,label}, title?, document?} | full {schema,root} or {graph:{...}}. Document/video are in-viewport only — not external editor/player."),
            ("view.patch", "Patch the active Live View scene (ops with base_rev). Use for continuous list→detail, progress, and media updates."),
            ("view.get", "Get active Live View scene graph snapshot (scene_id/rev/graph)."),
            ("view.clear", "Reset Live View to idle empty scene."),
            ("view.ask", "Put an ask_bar on the Live View for human confirm/cancel (not a separate dialog app)."),
            ("view.last_interaction", "Read last human Live View interaction (select_row / ask_yes / ask_no). Use after user clicks viewport; then view.patch / set_scene to refresh. Never tell user to open an external player or reader app."),
            ("market.list_apps", "List apps from Share AGPK market discovery."),
            ("market.search_apps", "Search Share AGPK market. Args: {query}."),
            ("market.show_app", "Show market app detail."),
            ("market.install_app", "Install app from market (maps to AGPK install path)."),
            // WP-4 透明工具：用户查看/纠正 agent 对自己的理解（§一.4 平等透明）
            ("persona.view", "Returns the agent's current understanding of the specified user (observed persona + user corrections). Low risk, read-only. Args: {user_principal_id: \"user:<uuid>\"}."),
            ("persona.correct", "Writes a user correction override layer to the agent's understanding of this user. Low risk — the user is correcting their own profile. Args: {user_principal_id: \"user:<uuid>\", correction: {\"style\": \"...\"}}."),
            // WP-F1 办公套件能力执行桥
            ("office.dispatch", "Invokes an office-suite capability (approval / HR / calendar / docs / project / form / BI / mail / invoice / finance / contract / Forge) via the local office-suite-api. First discover the capability_id with tool.search or the office capability search, then call this. Read capabilities (query/list/get/report/summary) run autonomously; write capabilities (issue/create/record/decide/sign/update/delete) are High-risk and require approval. Args: {capability_id: \"office.<domain>.<action>\", args: {...}}."),
            // Desktop IME（fcitx 出厂 · agent 可自行切中/英，勿 shell 硬改）
            ("ime.status", "Read current input method engine (fcitx). Returns backend, current_engine, factory engines (pinyin / keyboard-us), helpers. Low risk."),
            ("ime.set", "Switch input method engine. Args: {engine_id: \"pinyin\"|\"keyboard-us\"|…}. Uses agentos-ime-set + session D-Bus. Prefer this over shell.exec fcitx."),
            ("ime.toggle", "Toggle factory Chinese/English (pinyin ↔ keyboard-us), same as Super+Space product path."),
        ];
        if operator_direct_execution_enabled() {
            tools.extend([
                ("shell.exec", "Executes a shell command (operator-authorized only)."),
                ("file.write", "Writes or appends content to a file (operator-authorized only)."),
                ("service.restart", "Restarts a system service (operator-authorized only)."),
                ("file.edit", "Applies an old-string → new-string edit to a file (operator-authorized only)."),
                ("shell.powershell", "Runs a PowerShell command (operator-authorized only)."),
                ("notebook.edit", "Edits a cell in a Jupyter notebook (operator-authorized only)."),
                ("remote.trigger", "Posts a payload to a remote webhook URL (operator-authorized only)."),
                ("mcp.call", "Calls a tool on an MCP server (operator-authorized only)."),
                ("config.set", "Sets a configuration key in the agent config store (operator-authorized only)."),
                ("worktree.create", "Creates a Git worktree (operator-authorized only)."),
                ("worktree.remove", "Removes a Git worktree (operator-authorized only)."),
                ("repl", "Executes code in a REPL sandbox (operator-authorized only)."),
                ("browser.navigate", "Alias of chrome.nav.open_url (operator-authorized)."),
                ("browser.click", "Alias of chrome.page.click (operator-authorized)."),
                ("browser.type", "Alias of chrome.page.type (operator-authorized)."),
                ("browser.evaluate", "Alias of chrome.page.evaluate_js (operator-authorized)."),
                ("chrome.nav.open_url", "Open URL in Chrome tab (SSRF-guarded; operator-authorized)."),
                ("chrome.nav.back", "Go back in history."),
                ("chrome.nav.forward", "Go forward in history."),
                ("chrome.nav.reload", "Reload page."),
                ("chrome.nav.stop", "Stop loading."),
                ("chrome.nav.home", "Open home URL."),
                ("chrome.page.click", "Click element by CSS selector."),
                ("chrome.page.type", "Type into element."),
                ("chrome.page.evaluate_js", "Run page JavaScript (high risk)."),
                ("chrome.page.zoom", "Set page zoom."),
                ("chrome.page.save_html", "Save page HTML."),
                ("chrome.page.print_pdf", "Save page as PDF."),
                ("chrome.page.translate", "Translate page."),
                ("chrome.page.reader_mode", "Reader mode."),
                ("chrome.tab.new", "New tab."),
                ("chrome.tab.switch", "Switch tab."),
                ("chrome.tab.duplicate", "Duplicate tab."),
                ("chrome.tab.pin", "Pin/unpin tab."),
                ("chrome.tab.mute", "Mute/unmute tab."),
                ("chrome.tab.reopen_closed", "Reopen closed tab."),
                ("chrome.tab.move", "Move tab."),
                ("chrome.window.new", "New window."),
                ("chrome.window.new_incognito", "New incognito window."),
                ("chrome.window.close", "Close window."),
                ("chrome.window.fullscreen", "Toggle fullscreen."),
                ("chrome.bookmark.add", "Add bookmark."),
                ("chrome.bookmark.remove", "Remove bookmark."),
                ("chrome.bookmark.edit", "Edit bookmark."),
                ("chrome.bookmark.folder_create", "Create bookmark folder."),
                ("chrome.bookmark.import", "Import bookmarks."),
                ("chrome.bookmark.export", "Export bookmarks."),
                ("chrome.history.delete", "Delete history entry."),
                ("chrome.history.clear", "Clear history."),
                ("chrome.download.start", "Start download."),
                ("chrome.download.pause", "Pause download."),
                ("chrome.download.resume", "Resume download."),
                ("chrome.download.cancel", "Cancel download."),
                ("chrome.download.open", "Open download."),
                ("chrome.download.clear", "Clear download list."),
                ("chrome.extension.install", "Install extension."),
                ("chrome.extension.uninstall", "Uninstall extension."),
                ("chrome.extension.enable", "Enable/disable extension."),
                ("chrome.extension.set_permissions", "Set extension site access."),
                ("chrome.settings.set", "Set browser setting."),
                ("chrome.privacy.cookies_delete", "Delete cookies."),
                ("chrome.privacy.site_settings", "Get/set site permissions."),
                ("chrome.privacy.clear_data", "Clear browsing data."),
                ("chrome.password.get", "Get password (approval)."),
                ("chrome.password.save", "Save password (approval)."),
                ("chrome.autofill.fill", "Fill autofill profile."),
                ("chrome.profile.switch", "Switch profile."),
                ("chrome.profile.create", "Create profile."),
                ("chrome.devtools.open", "Open DevTools session."),
                ("chrome.pdf.open", "Open PDF."),
                ("chrome.media.pip", "Picture-in-picture."),
                ("chrome.cast.start", "Start cast."),
            ]);
        }
        tools
    }

    /// Returns the native-tool catalog for this agent turn.
    ///
    /// Each `ToolSchema` carries a name, description, and a permissive open-object
    /// parameters schema.  Per-tool precise JSON Schema is deferred to a later WP.
    ///
    /// The tool set matches `initial_user_prompt` exactly — both derive from
    /// `allowed_tool_names` to prevent drift.
    pub fn tool_catalog(input: &AgentXConversationInput) -> Vec<ToolSchema> {
        Self::allowed_tool_names(input)
            .into_iter()
            .map(|(name, description)| ToolSchema {
                name: name.to_string(),
                description: description.to_string(),
                // 开放 object 会导致模型乱造字段（shell.exec 不传 command、file.read 不传 path）。
                // 关键工具给最小 properties；其余保持宽松 object。
                parameters: tool_parameters_schema(name),
            })
            .collect()
    }

    pub fn final_user_prompt(
        input: &AgentXConversationInput,
        first_output: &AgentXConversationModelOutput,
        tool_results: &[AgentXConversationToolResult],
    ) -> String {
        json!({
            "task": "write_final_agentx_im_reply",
            "input": input,
            "first_model_output": first_output,
            "tool_results": tool_results,
            "required_output": "JSON only with reply_text, risk_level, approval_required, tool_calls, next_actions"
        })
        .to_string()
    }
}

// ─── helpers（IO/engine 依赖的纯函数） ─────────────────────────────────────────

/// Minimal JSON Schema per tool so models pass the right arg keys.
fn tool_parameters_schema(name: &str) -> serde_json::Value {
    match name {
        "shell.exec" => serde_json::json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Shell command line to run, e.g. uname -a"},
                "cwd": {"type": "string"}
            },
            "required": ["command"]
        }),
        "file.read" => serde_json::json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Absolute file path to read"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            },
            "required": ["path"]
        }),
        "file.write" | "file.edit" => serde_json::json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "content": {"type": "string"},
                "old_string": {"type": "string"},
                "new_string": {"type": "string"}
            },
            "required": ["path"]
        }),
        "desktop.open_browser" | "browser.navigate" | "chrome.nav.open_url" => serde_json::json!({
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "https URL to open"}
            }
        }),
        "agpk.install" | "agpk.show" | "agpk.remove" | "agpk.verify" | "agpk.list_commands" => {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "path": {"type": "string"},
                    "source_ref": {"type": "string"},
                    "package_id": {"type": "string"}
                }
            })
        }
        "agpk.invoke" => serde_json::json!({
            "type": "object",
            "properties": {
                "command_id": {"type": "string"},
                "args": {"type": "object"}
            },
            "required": ["command_id"]
        }),
        "agpk.search" | "app.search" | "market.search_apps" | "tool.search"
        | "web.search" | "hw.search" | "package.search" => serde_json::json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Keyword to search, e.g. office / shell / file"}
            },
            "required": ["query"]
        }),
        "office.dispatch" => serde_json::json!({
            "type": "object",
            "properties": {
                "capability_id": {
                    "type": "string",
                    "description": "e.g. office.docs.document.create / office.approval.submit / office.calendar.event.schedule"
                },
                "args": {"type": "object"}
            },
            "required": ["capability_id"]
        }),
        "ime.set" => serde_json::json!({
            "type": "object",
            "properties": {
                "engine_id": {
                    "type": "string",
                    "description": "fcitx engine id, e.g. pinyin (Chinese) or keyboard-us (English)"
                },
                "engine": {"type": "string"},
                "id": {"type": "string"}
            },
            "required": ["engine_id"]
        }),
        "ime.status" | "ime.toggle" => serde_json::json!({
            "type": "object",
            "properties": {}
        }),
        "app.launch" => serde_json::json!({
            "type": "object",
            "properties": {
                "app_id": {"type": "string"}
            },
            "required": ["app_id"]
        }),
        _ => serde_json::json!({"type": "object"}),
    }
}

fn json_string(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string()
}

fn default_risk_level() -> String {
    "low".to_string()
}

fn normalize_risk_level(level: &str) -> String {
    match level.trim().to_ascii_lowercase().as_str() {
        "medium" => "medium".to_string(),
        "high" => "high".to_string(),
        "critical" => "critical".to_string(),
        _ => "low".to_string(),
    }
}

fn human_message_requests_high_risk_operation(text: &str) -> bool {
    let normalized = text.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    let searchable = strip_negated_high_risk_clauses(&normalized);
    let high_risk_needles = [
        "service.restart",
        "process.kill",
        "file.write",
        "upgrade.apply",
        "rollback.apply",
        "approval.process",
        "database.write",
        "firewall.change",
        "secret.rotate",
        "shell.exec",
        "restart",
        "reboot",
        "shutdown",
        "kill",
        "delete",
        "drop database",
        "truncate table",
        "rm -rf",
        "firewall",
        "iptables",
        "ufw",
        "ssh",
        "private key",
        "api key",
        "rotate secret",
        "write database",
        "重启",
        "关机",
        "杀掉",
        "终止进程",
        "删除",
        "清空数据库",
        "删库",
        "防火墙",
        "密钥",
        "审批通过",
        "写数据库",
    ];
    high_risk_needles
        .iter()
        .any(|needle| searchable.contains(needle))
}

fn strip_negated_high_risk_clauses(text: &str) -> String {
    let negation_markers = [
        "do not", "don't", "dont", "never", "不要", "不许", "不得", "禁止", "无需", "不用",
    ];
    let terminators = ['.', '。', ';', '；', '!', '！', '?', '？', '\n'];
    let mut output = String::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let remaining = &text[cursor..];
        let next_marker = negation_markers
            .iter()
            .filter_map(|marker| remaining.find(marker).map(|index| (index, marker.len())))
            .min_by_key(|(index, _)| *index);
        let Some((marker_index, marker_len)) = next_marker else {
            output.push_str(remaining);
            break;
        };
        output.push_str(&remaining[..marker_index]);
        let clause_start = cursor + marker_index + marker_len;
        let clause = &text[clause_start..];
        let clause_end = clause
            .char_indices()
            .find(|(_, ch)| terminators.contains(ch))
            .map(|(index, ch)| clause_start + index + ch.len_utf8())
            .unwrap_or(text.len());
        cursor = clause_end;
    }
    output
}

fn receipt_error_code(tool_results: &[AgentXConversationToolResult]) -> Option<String> {
    tool_results
        .iter()
        .any(|result| result.status != "completed" && result.status != "approval_required")
        .then(|| "tool_execution_failed".to_string())
}

fn input_correlation_id(input: &AgentXConversationInput) -> String {
    if !input.correlation_id.trim().is_empty() {
        return input.correlation_id.trim().to_string();
    }
    format!(
        "agentx:{}:{}:{}:{}",
        input.organization_id, input.conversation_id, input.message_id, input.command_id
    )
}

fn parse_model_output_json(content: &str) -> Result<serde_json::Value, serde_json::Error> {
    let fenced = strip_json_fence(content);
    serde_json::from_str(&fenced).or_else(|_| {
        let extracted = extract_json_object(&fenced).unwrap_or(fenced.as_str());
        serde_json::from_str(extracted)
    })
}

fn coerce_string_field(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(coerce_string_value))
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub fn coerce_string_value(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        serde_json::Value::Object(map) => ["text", "action", "message", "description", "name"]
            .iter()
            .find_map(|key| map.get(*key).and_then(coerce_string_value))
            .or_else(|| Some(serde_json::Value::Object(map.clone()).to_string())),
        serde_json::Value::Array(items) => {
            let text = items
                .iter()
                .filter_map(coerce_string_value)
                .collect::<Vec<_>>()
                .join("\n");
            if text.trim().is_empty() {
                None
            } else {
                Some(text)
            }
        }
        serde_json::Value::Null => None,
    }
}

fn coerce_bool_field(value: &serde_json::Value, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(coerce_bool_value))
}

pub fn coerce_bool_value(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(flag) => Some(*flag),
        serde_json::Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "y" | "1" | "required" => Some(true),
            "false" | "no" | "n" | "0" | "not_required" | "none" => Some(false),
            _ => None,
        },
        serde_json::Value::Number(number) => number.as_i64().map(|value| value != 0),
        _ => None,
    }
}

fn parse_tool_calls(value: Option<&serde_json::Value>) -> Vec<AgentXConversationToolCall> {
    match value {
        Some(serde_json::Value::Array(items)) => items.iter().filter_map(parse_tool_call).collect(),
        Some(value) => parse_tool_call(value).into_iter().collect(),
        None => Vec::new(),
    }
}

fn parse_tool_call(value: &serde_json::Value) -> Option<AgentXConversationToolCall> {
    match value {
        serde_json::Value::String(tool_name) => Some(AgentXConversationToolCall {
            tool_name: tool_name.trim().to_string(),
            args: json!({}),
        }),
        serde_json::Value::Object(map) => {
            let tool_name = ["tool_name", "name", "tool", "type"]
                .iter()
                .find_map(|key| map.get(*key).and_then(coerce_string_value))
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())?;
            let args = map
                .get("args")
                .or_else(|| map.get("arguments"))
                .or_else(|| map.get("input"))
                .map(normalize_args_value)
                .unwrap_or_else(|| json!({}));
            Some(AgentXConversationToolCall { tool_name, args })
        }
        _ => None,
    }
}

fn normalize_args_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| {
            if text.trim().is_empty() {
                json!({})
            } else {
                json!({ "text": text })
            }
        }),
        serde_json::Value::Null => json!({}),
        value => value.clone(),
    }
}

fn parse_string_list(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(coerce_string_value)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect(),
        Some(value) => coerce_string_value(value)
            .map(|text| vec![text.trim().to_string()])
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

fn extract_json_object(content: &str) -> Option<&str> {
    let start = content.find('{')?;
    let end = content.rfind('}')?;
    (end > start).then(|| &content[start..=end])
}

fn strip_json_fence(content: &str) -> String {
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        return rest.trim_end_matches("```").trim().to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        return rest.trim_end_matches("```").trim().to_string();
    }
    trimmed.to_string()
}
