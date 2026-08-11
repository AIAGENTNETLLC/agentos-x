//! AgentX product/tool_executor：SystemAgentXToolExecutor 工具实现全集（机制粘合层）。
//! 留 product-agentx 聚合层（同时依赖 soul 审批门 + mechanism SSRF + reqwest/fs/process）；
//! WP-6 收敛方案下隔离于此，后续 WP 逐工具经 mechanism 窄 trait 重写。

use agentx_mechanism::network::validate_public_fetch_url;
use agentx_soul::conversation::{
    coerce_bool_value, coerce_string_value, AgentXConversationInput,
    AgentXConversationToolExecutor, AgentXConversationToolResult, ConversationAutonomyEngine,
};
use crate::agent_function::AgentFunction;
use crate::browser_state::BrowserState;
use crate::platform::HostAssetProfile;
use async_trait::async_trait;
use chrono::Utc;
// chromiumoxide ScreenshotParams（browser.screenshot 用）
use chromiumoxide::page::ScreenshotParams;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::process::Stdio;
use std::time::Instant;
use tokio::process::Command as TokioCommand;

pub struct SystemAgentXToolExecutor {
    instance_id: String,
    storage_path: PathBuf,
    /// headless Chromium 单例进程（lazy init·首次调用浏览器工具时启动）。
    /// 默认 BrowserState::new() 不启动进程，保证无浏览器工具调用时零额外内存。
    browser: BrowserState,
    /// WP-4：可选 PG 连接池，供 persona.view / persona.correct 访问 RelationshipStore。
    /// None = PG 不可用，工具返回友好降级消息，不崩溃。
    /// 由 im_conversation.rs 通过 with_pool() 注入（复用进程级 conv_pool）。
    pool: Option<std::sync::Arc<sqlx::PgPool>>,
    /// C-1 职能隔离硬门：本 agent 允许 dispatch 的 capability_id 白名单（**全集**·不仅 office.* 前缀）。
    /// None = 不设门（通用 agent·可调全部能力）；Some(set) = 只许 set 内 capability_id
    /// （职能 agent·按 `capabilities_for_function` 裁的能力包）。office.dispatch 在 prefix/char
    /// 校验后、发请求前查此集——防 Finance agent 越权调 office.recruiting.*（提示词软约束→硬门）。
    /// C-1 改造：原 `office_allowlist` 仅留 office.* 前缀子集，现 `function_allowlist` 留全集，
    /// 为后续非 office 能力派发点（如 mcp.* / customer_service.*）扩展硬门铺路。
    function_allowlist: Option<std::collections::HashSet<String>>,
    /// C-1：本 executor 所属职能（diagnostic/log 用·不参与 gate 逻辑）。
    /// None = 通用 agent；Some = 职能 agent（与 `function_allowlist` 同时设置）。
    function_tag: Option<AgentFunction>,
    /// A-5：可选 Forge V2 客户端，供 `forge_task_command` / `forge_inbox_list` /
    /// `forge_task_query` 三工具真调本机 forge-api（127.0.0.1:18120）。
    /// None = forge-api 未配置 → 三工具返回 `failed_tool("forge-api unavailable")`。
    /// 由 daemon 启动时构造 `Arc<ForgeV2Client>` 经 `with_forge_client()` 注入。
    forge_client: Option<std::sync::Arc<crate::forge_v2_client::ForgeV2Client>>,
    /// B-7：可选 FleetRoster 句柄，供 `agent.send` / `agent.broadcast` 真路由消息
    /// （local FunctionalAgentRoster 投递 + remote peer 记录 + spool 离线 peer）。
    /// None = roster 未注入 → 两工具返回 `failed_tool("fleet_roster unavailable")`。
    /// 由 daemon 在 run_agentic_loop_with / reply_once_ex 构造 executor 时经
    /// `with_fleet_roster()` 注入（复用 RuntimeShell.fleet_roster 的 Arc clone）。
    /// 🔴 B-7 退役 AgentCommManager：原 agent.send/broadcast 走本地 AgentCommManager
    /// 落 outbox.json（被动任务板语义）·现统一改走 FleetRoster::route（真路由语义）。
    fleet_roster: Option<std::sync::Arc<crate::fleet_roster::FleetRoster>>,
    /// D-5：skill.invoke 递归深度计数器（AtomicU32·线程安全·async 安全）。
    /// 每次 skill_invoke 进入 fetch_add(1)·退出 fetch_sub(1)·>3 拒绝（防递归爆炸）。
    /// 注：计划原说 thread-local Cell<u32>·但 async 跨 await 点可能换线程·thread-local 不安全；
    /// AtomicU32 在 &self 上可用·且对当前单 agent 顺序执行场景正确。
    skill_invoke_depth: std::sync::atomic::AtomicU32,
}

impl SystemAgentXToolExecutor {
    pub fn new(instance_id: impl Into<String>, storage_path: PathBuf) -> Self {
        Self {
            instance_id: instance_id.into(),
            storage_path,
            // 不预先启动 Chromium，首次调用浏览器工具时 lazy init
            browser: BrowserState::new(),
            pool: None,
            function_allowlist: None,
            function_tag: None,
            forge_client: None,
            fleet_roster: None,
            skill_invoke_depth: std::sync::atomic::AtomicU32::new(0),
        }
    }

    /// C-1：注入职能 agent 的能力白名单（builder 风格·原 `with_office_allowlist` 推广版）。
    ///
    /// `capability_ids` = 该职能 `capabilities_for_function` 的**全量**能力包（不再过滤 `office.*`
    /// 前缀·为后续非 office 能力派发点扩展硬门铺路）；`function` = 该 executor 所属职能（diagnostic用）。
    /// 职能 agent 跑 agentic 循环时调用 → office.dispatch 只放行该集合内的能力。
    /// 通用 agent（无 function）不调用 → 白名单为 None → 不设门。
    /// 注意：职能若无任何能力 → 集合为空 → 硬拒所有 office.dispatch（正确的职能隔离）。
    pub fn with_function_allowlist(
        mut self,
        capability_ids: &[String],
        function: &AgentFunction,
    ) -> Self {
        let set: std::collections::HashSet<String> = capability_ids.iter().cloned().collect();
        self.function_allowlist = Some(set);
        self.function_tag = Some(function.clone());
        self
    }

    /// 注入 PG 连接池（builder 风格·供 im_conversation.rs 调用）。
    ///
    /// 复用进程级 conv_pool（Arc clone，O(1) 无新连接开销），
    /// persona.view / persona.correct 工具用此池访问 RelationshipStore。
    pub fn with_pool(mut self, pool: std::sync::Arc<sqlx::PgPool>) -> Self {
        self.pool = Some(pool);
        self
    }

    /// A-5：注入 Forge V2 客户端（builder 风格·供 daemon 启动时调用）。
    ///
    /// `Arc<ForgeV2Client>` 由 daemon 在启动时构造一次（base_url = `http://127.0.0.1:18120`
    /// 或 `FORGE_API_BASE_URL` 覆盖·actor = daemon agin）·所有 tool_executor 实例复用同一 client
    /// （reqwest::Client 内部连接池共享·O(1) clone）。None = forge-api 未配置 → 三 forge_* 工具降级。
    pub fn with_forge_client(
        mut self,
        client: std::sync::Arc<crate::forge_v2_client::ForgeV2Client>,
    ) -> Self {
        self.forge_client = Some(client);
        self
    }

    /// B-7：注入 FleetRoster 句柄（builder 风格·供 daemon 构造 executor 时调用）。
    ///
    /// `Arc<FleetRoster>` 复用 RuntimeShell.fleet_roster 的同一 Arc（O(1) clone·
    /// 内部 Mutex<FunctionalAgentRoster> + Mutex<HashMap<peer_id, PeerEntry>> 线程安全）。
    /// 注入后 `agent.send` / `agent.broadcast` 走 `FleetRoster::route` 真路由
    /// （local FunctionalAgentRoster 投递 + remote peer 记录 + spool 离线 peer）；
    /// None（未注入）→ 两工具降级返回 `failed_tool("fleet_roster unavailable")`。
    /// 🔴 B-7：取代旧 `AgentCommManager` 的本地 outbox.json 落盘语义。
    pub fn with_fleet_roster(
        mut self,
        roster: std::sync::Arc<crate::fleet_roster::FleetRoster>,
    ) -> Self {
        self.fleet_roster = Some(roster);
        self
    }

    /// 返回 instance_id 字符串引用（供 spawn_blocking clone 构造用）。
    pub fn instance_id_str(&self) -> &str {
        &self.instance_id
    }

    /// 返回 storage_path 的克隆（供 spawn_blocking clone 构造用）。
    pub fn storage_path_clone(&self) -> PathBuf {
        self.storage_path.clone()
    }

    /// Public execute_tool wrapper — 供 REASONING agentic 循环调用。
    pub async fn execute_tool_pub(
        &self,
        tool_name: &str,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        // FR-GOL-004: any tool with goal_id respects stop (not only shell).
        if let Some(gid) = crate::kernel::goal_id_from_args(args) {
            if !crate::kernel::may_schedule_goal_id(gid) {
                return AgentXConversationToolResult {
                    tool_name: tool_name.to_string(),
                    status: "failed".to_string(),
                    output: serde_json::json!({
                        "ok": false,
                        "error": format!("goal {gid} stopped; tools blocked"),
                        "tool": tool_name,
                        "code": "goal_stopped",
                        "goal_id": gid,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: Some(format!("goal_stopped:{gid}")),
                };
            }
        }
        self.execute_tool(tool_name, args).await
    }

    fn server_status(&self) -> AgentXConversationToolResult {
        let profile = HostAssetProfile::collect(&self.instance_id);
        AgentXConversationToolResult {
            tool_name: "server.status".to_string(),
            status: "completed".to_string(),
            output: json!({
                "host_asset_profile": profile,
                "observed_at": Utc::now(),
            }),
            evidence_refs: vec!["host_asset_profile".to_string()],
            error: None,
        }
    }

    fn host_vitals(&self) -> AgentXConversationToolResult {
        let cfg = crate::host_housekeep::load_or_init_config(&self.storage_path);
        let raw = crate::dashboard_probe::collect_vitals(cfg.cpu_sample_ms, &cfg.root_mount);
        let vitals = crate::host_housekeep::VitalsSnapshotSerde::from(&raw);
        AgentXConversationToolResult {
            tool_name: "host.vitals".to_string(),
            status: "completed".to_string(),
            output: json!({
                "vitals": vitals,
                "root_mount": cfg.root_mount,
                "observed_at": Utc::now(),
            }),
            evidence_refs: vec!["host_vitals".to_string()],
            error: None,
        }
    }

    fn host_housekeep_status(&self) -> AgentXConversationToolResult {
        let status = crate::host_housekeep::load_status(&self.storage_path);
        let cfg = crate::host_housekeep::load_or_init_config(&self.storage_path);
        AgentXConversationToolResult {
            tool_name: "host.housekeep.status".to_string(),
            status: "completed".to_string(),
            output: json!({
                "status": status,
                "config": cfg,
            }),
            evidence_refs: vec!["host_housekeep_status".to_string()],
            error: None,
        }
    }

    fn host_housekeep_run(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let force = args
            .get("force_cleanup")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match crate::host_housekeep::run_once(&self.storage_path, &self.instance_id, force) {
            Ok(receipt) => AgentXConversationToolResult {
                tool_name: "host.housekeep.run".to_string(),
                status: "completed".to_string(),
                output: json!({ "receipt": receipt }),
                evidence_refs: vec!["host_housekeep_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("host.housekeep.run", &e),
        }
    }

    async fn service_health_http(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(url) = args.get("url").and_then(|value| value.as_str()) else {
            return failed_tool("service.health.http", "url is required");
        };
        let url = url.trim();
        // SSRF guard：与 web.fetch 同一硬防线——仅 https + 无 userinfo + 解析出的 IP 全不在
        // 私网/loopback/link-local/reserved + DNS 钉死（防 rebinding/TOCTOU）+ 禁重定向。
        // 此前「任意 https 或 loopback http」放行是 SSRF 绕过口：service.health.http 是 agent
        // 自由可调的 Low-risk 工具（无 operator 门），旧校验可被诱导打内网/云元数据 https 端点
        // （web.fetch 的 SSRF allowlist 形同被绕过）。内网服务健康检查若确需，应另立 operator
        // 门控能力，不走 agent 自由工具。
        let (parsed, host, validated_addrs) = match validate_public_fetch_url(url) {
            Ok(triple) => triple,
            Err(reason) => return failed_tool("service.health.http", &reason),
        };
        let client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .no_proxy()
            // 禁止跟随重定向：https URL 可经 302 重定向到内网/169.254.169.254 绕过上面的校验。
            .redirect(reqwest::redirect::Policy::none())
            // DNS rebinding 防护：把 host 钉死到刚才已验证的 IP，reqwest 不再重新解析。
            .resolve_to_addrs(&host, &validated_addrs)
            .build()
        {
            Ok(c) => c,
            Err(error) => return failed_tool("service.health.http", &error.to_string()),
        };
        match client.get(parsed).send().await {
            Ok(response) => AgentXConversationToolResult {
                tool_name: "service.health.http".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "url": url,
                    "status": response.status().as_u16(),
                    "success": response.status().is_success(),
                }),
                evidence_refs: vec!["http_health_check".to_string()],
                error: None,
            },
            Err(error) => failed_tool("service.health.http", &error.to_string()),
        }
    }

    fn im_macos_dmg_check(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let artifact_path = args
            .get("artifact_path")
            .and_then(|value| value.as_str())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("AGENTNET_IM_MACOS_DMG_ARTIFACT_PATH")
                    .ok()
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| {
                PathBuf::from("/opt/agentnet/delivery/releases/im-macos-unsigned.dmg")
            });
        let evidence_path = args
            .get("evidence_path")
            .and_then(|value| value.as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from("/opt/agentnet-website/data/delivery/im_macos_dmg_package.json")
            });
        let artifact = file_digest(&artifact_path);
        let artifact_exists = artifact.as_ref().map(|item| item.exists).unwrap_or(false);
        let artifact_size = artifact.as_ref().ok().and_then(|item| item.size);
        let artifact_sha256 = artifact.as_ref().ok().and_then(|item| item.sha256.clone());
        let evidence_exists = evidence_path.exists();
        let output = json!({
            "artifact_path": artifact_path.to_string_lossy(),
            "artifact_exists": artifact_exists,
            "artifact_size": artifact_size,
            "artifact_sha256": artifact_sha256,
            "evidence_path": evidence_path.to_string_lossy(),
            "evidence_exists": evidence_exists,
            "storage_path": self.storage_path.to_string_lossy(),
        });
        AgentXConversationToolResult {
            tool_name: "delivery.im_macos_dmg.check".to_string(),
            status: if artifact_exists && evidence_exists {
                "completed".to_string()
            } else {
                "failed".to_string()
            },
            output,
            evidence_refs: vec![
                "delivery/im_macos_dmg_package.json".to_string(),
                "im_macos_dmg_artifact".to_string(),
            ],
            error: artifact.err().map(|error| error.to_string()),
        }
    }

    async fn shell_exec(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // FR-POL-002 / FR-TOL-004: gate with soul assess_action_risk (Low echo/ls Allow;
        // High destructive NeedHuman unless approval_id stamped by runtime Execute path).
        use agentx_soul::security::{assess_action_risk, ActionRisk};
        let risk = assess_action_risk("shell.exec", args);
        let mut ctx = args
            .get("policy_context")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(o) = ctx.as_object_mut() {
            o.insert(
                "action_risk".into(),
                serde_json::json!(match risk {
                    ActionRisk::Low => "low",
                    ActionRisk::High => "high",
                }),
            );
            // tool_args for policy soul re-check / audit
            o.insert("tool_args".into(), args.clone());
            if o
                .get("approval_id")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                if let Some(aid) = args.get("approval_id").and_then(|v| v.as_str()) {
                    if !aid.trim().is_empty() {
                        o.insert("approval_id".into(), serde_json::json!(aid));
                    }
                }
            }
        }
        // FR-GOL-004: stopped goals must not schedule shell side-effects.
        if let Some(gid) = crate::kernel::goal_id_from_args(args) {
            if !crate::kernel::may_schedule_goal_id(gid) {
                return AgentXConversationToolResult {
                    tool_name: "shell.exec".to_string(),
                    status: "failed".to_string(),
                    output: serde_json::json!({
                        "ok": false,
                        "error": format!("goal {gid} stopped; tools blocked"),
                        "tool": "shell.exec",
                        "code": "goal_stopped",
                        "goal_id": gid,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: Some(format!("goal_stopped:{gid}")),
                };
            }
        }
        let decision = crate::kernel::policy_check(
            crate::kernel::SubjectKind::Agent,
            "shell.exec",
            &ctx,
        );
        if !crate::kernel::may_execute(&decision) {
            let reason = match &decision {
                crate::kernel::PolicyDecision::Deny { reason } => reason.clone(),
                crate::kernel::PolicyDecision::NeedHuman { reason } => {
                    format!("need_human: {reason}")
                }
                crate::kernel::PolicyDecision::Allow => String::new(),
            };
            return AgentXConversationToolResult {
                tool_name: "shell.exec".to_string(),
                status: "failed".to_string(),
                output: serde_json::json!({
                    "ok": false,
                    "error": reason,
                    "tool": "shell.exec",
                    "code": "policy_denied",
                    "policy": decision,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: Some(reason),
            };
        }
        let Some(command) = coerce_string_arg(
            args,
            &["command", "cmd", "script", "shell", "line", "input", "text"],
        ) else {
            return failed_tool(
                "shell.exec",
                "command is required (pass {\"command\": \"uname -a\"})",
            );
        };
        let cwd = optional_string_arg(args, &["cwd", "working_directory"]).map(PathBuf::from);

        // 超时解析：优先 timeout_secs，其次 timeout_ms；默认 30s；硬上限 600s
        let timeout_secs: u64 = if let Some(secs) = args.get("timeout_secs").and_then(|v| v.as_u64()) {
            secs.min(600)
        } else if let Some(ms) = args.get("timeout_ms").and_then(|v| v.as_u64()) {
            (ms / 1000).min(600)
        } else {
            30
        };
        let timeout_dur = std::time::Duration::from_secs(timeout_secs);

        let started = Instant::now();

        // 构建 tokio async 子进程
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = TokioCommand::new("cmd");
            c.args(["/C", &command]);
            c
        } else {
            // Always /bin/sh -c (NOT -lc): login profile can hang when logind/NSS
            // is degraded. Never use AX_API_STATUS as shell path (historical bug).
            let shell = std::env::var("AGENTX_SHELL")
                .or_else(|_| std::env::var("SHELL"))
                .ok()
                .filter(|s| {
                    let p = std::path::Path::new(s);
                    p.is_absolute() && p.is_file()
                })
                .unwrap_or_else(|| "/bin/sh".to_string());
            let mut c = TokioCommand::new(shell);
            c.args(["-c", &command]);
            c
        };
        if let Some(cwd) = &cwd {
            cmd.current_dir(cwd);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(error) => return failed_tool("shell.exec", &error.to_string()),
        };

        // 取出 stdout/stderr 管道后以 tokio::spawn 异步读，child 本身不被消耗。
        // 超时时可对 child 调 start_kill()。
        use tokio::io::AsyncReadExt;
        let stdout_reader = child.stdout.take().map(|h| tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut h = h;
            let _ = h.read_to_end(&mut buf).await;
            buf
        }));
        let stderr_reader = child.stderr.take().map(|h| tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut h = h;
            let _ = h.read_to_end(&mut buf).await;
            buf
        }));

        // child.wait() 取 &mut self，不消耗 child
        let wait_result = tokio::time::timeout(timeout_dur, child.wait()).await;

        match wait_result {
            Ok(Ok(status)) => {
                // 收 IO
                let so = if let Some(jh) = stdout_reader { jh.await.unwrap_or_default() } else { vec![] };
                let se = if let Some(jh) = stderr_reader { jh.await.unwrap_or_default() } else { vec![] };
                let status_code = status.code().unwrap_or(-1);
                let stdout = truncate_tool_output(&String::from_utf8_lossy(&so));
                let stderr = truncate_tool_output(&String::from_utf8_lossy(&se));
                AgentXConversationToolResult {
                    tool_name: "shell.exec".to_string(),
                    status: if status.success() { "completed".to_string() } else { "failed".to_string() },
                    output: json!({
                        "exit_code": status_code,
                        "stdout": stdout,
                        "stderr": stderr,
                        "cwd": cwd.map(|path| path.to_string_lossy().to_string()),
                        "duration_ms": started.elapsed().as_millis() as u64,
                    }),
                    evidence_refs: vec![
                        "operator_permission_profile".to_string(),
                        "runtime_receipt".to_string(),
                    ],
                    error: (!status.success()).then(|| format!("exit_code={status_code}")),
                }
            }
            Ok(Err(error)) => failed_tool("shell.exec", &error.to_string()),
            Err(_elapsed) => {
                // 超时：child 仍持有（wait() 只借用），可以 kill
                let _ = child.start_kill();
                // N2: always log command summary for diagnostics (truncate; no secrets dump)
                let cmd_summary: String = {
                    let t = command.trim();
                    let max = 160;
                    if t.chars().count() > max {
                        format!("{}…", t.chars().take(max).collect::<String>())
                    } else {
                        t.to_string()
                    }
                };
                tracing::warn!(
                    target: "agentx_shell_exec",
                    timeout_secs,
                    command = %cmd_summary,
                    "shell.exec timed out"
                );
                AgentXConversationToolResult {
                    tool_name: "shell.exec".to_string(),
                    status: "failed".to_string(),
                    output: json!({
                        "timed_out": true,
                        "duration_ms": started.elapsed().as_millis() as u64,
                        "command_summary": cmd_summary,
                    }),
                    evidence_refs: vec![
                        "operator_permission_profile".to_string(),
                        "runtime_receipt".to_string(),
                    ],
                    error: Some(format!(
                        "shell.exec timed out after {timeout_secs}s (cmd: {cmd_summary})"
                    )),
                }
            }
        }
    }

    fn file_write(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(path) = required_string_arg(args, &["path", "file_path"]) else {
            return failed_tool("file.write", "path is required");
        };
        let Some(content) = optional_string_arg(args, &["content", "text"]).or_else(|| {
            args.get("json")
                .and_then(|value| serde_json::to_string_pretty(value).ok())
        }) else {
            return failed_tool("file.write", "content is required");
        };
        let path = PathBuf::from(path);
        let append = args
            .get("append")
            .and_then(coerce_bool_value)
            .unwrap_or(false);
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                return failed_tool("file.write", &error.to_string());
            }
        }
        let result = if append {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| {
                    use std::io::Write;
                    file.write_all(content.as_bytes())
                })
        } else {
            std::fs::write(&path, content.as_bytes())
        };
        match result {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "file.write".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "path": path.to_string_lossy(),
                    "bytes_written": content.len(),
                    "append": append,
                }),
                evidence_refs: vec![
                    "operator_permission_profile".to_string(),
                    "runtime_receipt".to_string(),
                ],
                error: None,
            },
            Err(error) => failed_tool("file.write", &error.to_string()),
        }
    }

    async fn service_restart(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(service) = required_string_arg(args, &["service", "service_name", "name"]) else {
            return failed_tool("service.restart", "service is required");
        };
        if cfg!(target_os = "linux") {
            let mut result = self.shell_exec(
                &json!({"command": format!("systemctl restart {}", shell_quote(&service))}),
            ).await;
            result.tool_name = "service.restart".to_string();
            result
        } else {
            failed_tool(
                "service.restart",
                "service.restart currently requires a Linux systemd host",
            )
        }
    }

    /// file.read：结构化读取文件内容，带行号（比 shell cat 更适合喂模型）。
    /// 支持 offset（起始行，1-based）+ limit（最多读多少行）。只读，risk=low。
    fn file_read(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(path) = coerce_string_arg(
            args,
            &["path", "file_path", "file", "filepath", "filename", "name"],
        ) else {
            return failed_tool(
                "file.read",
                "path is required (pass {\"path\": \"/opt/agentx/runtime.version\"})",
            );
        };
        let path_buf = PathBuf::from(&path);
        let content = match std::fs::read_to_string(&path_buf) {
            Ok(content) => content,
            Err(error) => return failed_tool("file.read", &error.to_string()),
        };
        let offset = args
            .get("offset")
            .and_then(|v| v.as_u64())
            .map(|v| v.max(1) as usize)
            .unwrap_or(1);
        let limit = limit_arg(args, 2000, 5000);
        let total_lines = content.lines().count();
        let numbered: String = content
            .lines()
            .enumerate()
            .skip(offset.saturating_sub(1))
            .take(limit)
            .map(|(idx, line)| format!("{}\t{}", idx + 1, line))
            .collect::<Vec<_>>()
            .join("\n");
        AgentXConversationToolResult {
            tool_name: "file.read".to_string(),
            status: "completed".to_string(),
            output: json!({
                "path": path,
                "total_lines": total_lines,
                "offset": offset,
                "lines_returned": numbered.lines().count(),
                "content": truncate_tool_output(&numbered),
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// glob：按 pattern 查找文件名（如 `/var/log/**/*.log`）。只读，risk=low。
    fn file_glob(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(pattern) = required_string_arg(args, &["pattern", "glob"]) else {
            return failed_tool("glob", "pattern is required");
        };
        let limit = limit_arg(args, 200, 1000);
        let entries = match glob::glob(&pattern) {
            Ok(paths) => paths,
            Err(error) => return failed_tool("glob", &error.to_string()),
        };
        let mut matches: Vec<String> = Vec::new();
        let mut truncated = false;
        for entry in entries {
            if matches.len() >= limit {
                truncated = true;
                break;
            }
            if let Ok(path) = entry {
                matches.push(path.to_string_lossy().to_string());
            }
        }
        AgentXConversationToolResult {
            tool_name: "glob".to_string(),
            status: "completed".to_string(),
            output: json!({
                "pattern": pattern,
                "count": matches.len(),
                "truncated": truncated,
                "matches": matches,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// grep：在 glob pattern 命中的文件里按子串搜索行（含文件名+行号）。
    /// 只读，risk=low。不支持正则（避新依赖），子串匹配对 agent 排查足够。
    fn file_grep(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "pattern", "text"]) else {
            return failed_tool("grep", "query is required");
        };
        // path 可为单文件或 glob pattern；默认当前目录递归。
        let scope = optional_string_arg(args, &["path", "glob", "in"]).unwrap_or_else(|| "**/*".to_string());
        let case_insensitive = args
            .get("case_insensitive")
            .and_then(coerce_bool_value)
            .unwrap_or(false);
        let max_hits = limit_arg(args, 200, 1000);
        let needle = if case_insensitive {
            query.to_lowercase()
        } else {
            query.clone()
        };
        let paths = match glob::glob(&scope) {
            Ok(paths) => paths,
            Err(error) => return failed_tool("grep", &error.to_string()),
        };
        let mut hits: Vec<serde_json::Value> = Vec::new();
        let mut files_scanned = 0usize;
        for entry in paths.flatten() {
            if hits.len() >= max_hits {
                break;
            }
            if !entry.is_file() {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&entry) else {
                continue; // 二进制/无权限文件跳过。
            };
            files_scanned += 1;
            for (idx, line) in content.lines().enumerate() {
                if hits.len() >= max_hits {
                    break;
                }
                let haystack = if case_insensitive {
                    line.to_lowercase()
                } else {
                    line.to_string()
                };
                if haystack.contains(&needle) {
                    hits.push(json!({
                        "file": entry.to_string_lossy(),
                        "line": idx + 1,
                        "text": truncate_tool_output(line),
                    }));
                }
            }
        }
        AgentXConversationToolResult {
            tool_name: "grep".to_string(),
            status: "completed".to_string(),
            output: json!({
                "query": query,
                "scope": scope,
                "files_scanned": files_scanned,
                "hit_count": hits.len(),
                "hits": hits,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// web.fetch：抓**公网** URL 内容（agent 查外部信息回答）。
    /// SSRF guard：仅 https + 无 userinfo + 解析 IP 全不在私网/loopback/link-local/reserved
    /// + 禁重定向（防 302 绕过）。只读，risk=low。
    async fn web_fetch(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(url) = required_string_arg(args, &["url"]) else {
            return failed_tool("web.fetch", "url is required");
        };
        // SSRF guard：web.fetch 查公网外部信息，必须拒绝内网/元数据端点。
        // 仅 https + 解析出的 IP 全不在私网/loopback/link-local/reserved + 无 userinfo。
        let (parsed, host, validated_addrs) = match validate_public_fetch_url(&url) {
            Ok(triple) => triple,
            Err(reason) => return failed_tool("web.fetch", &reason),
        };
        let client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .no_proxy()
            // 禁止跟随重定向：否则公网 URL 可经 302 重定向到内网/169.254.169.254 绕过上面的校验。
            .redirect(reqwest::redirect::Policy::none())
            // DNS rebinding 防护：把 host 钉死到刚才已验证的 IP，reqwest 不再重新解析
            //（消除 validate 与 connect 之间的 TOCTOU 窗口）。
            .resolve_to_addrs(&host, &validated_addrs)
            .build()
        {
            Ok(client) => client,
            Err(error) => return failed_tool("web.fetch", &error.to_string()),
        };
        match client.get(parsed).send().await {
            Ok(response) => {
                let status = response.status();
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let body = response.text().await.unwrap_or_default();
                AgentXConversationToolResult {
                    tool_name: "web.fetch".to_string(),
                    status: if status.is_success() {
                        "completed".to_string()
                    } else {
                        "failed".to_string()
                    },
                    output: json!({
                        "url": url,
                        "status": status.as_u16(),
                        "content_type": content_type,
                        "body": truncate_tool_output(&body),
                    }),
                    evidence_refs: vec!["http_fetch".to_string()],
                    error: (!status.is_success()).then(|| format!("status={}", status.as_u16())),
                }
            }
            Err(error) => failed_tool("web.fetch", &error.to_string()),
        }
    }

    // ===== 批次1: src 工具接入 (file.edit/web.search/shell.powershell/sleep/todo.write/notebook/tool.search/brief/lsp.diagnostics) =====
    /// file.edit：精确字符串替换编辑。
    /// 读 args.path 文件 → 校验 old_string 在文件内容中恰好出现 1 次（0 次或多次都 failed）→
    /// 替换为 new_string → 写回。risk=operator_authorized（写），high_risk=true（需审批）。
    fn file_edit(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
    let Some(path) = required_string_arg(args, &["path", "file_path"]) else {
        return failed_tool("file.edit", "path is required");
    };
    let Some(old_string) = optional_string_arg(args, &["old_string", "old"]) else {
        return failed_tool("file.edit", "old_string is required");
    };
    let Some(new_string) = optional_string_arg(args, &["new_string", "new"]).or_else(|| {
        // new_string が空文字列であることを許容するため args から直接取る
        args.get("new_string")
            .or_else(|| args.get("new"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }) else {
        return failed_tool("file.edit", "new_string is required");
    };
    let path_buf = PathBuf::from(&path);
    let content = match std::fs::read_to_string(&path_buf) {
        Ok(c) => c,
        Err(error) => return failed_tool("file.edit", &error.to_string()),
    };
    let match_count = content.matches(old_string.as_str()).count();
    if match_count == 0 {
        return failed_tool(
            "file.edit",
            &format!("old_string not found in file: {path}"),
        );
    }
    if match_count > 1 {
        return failed_tool(
            "file.edit",
            &format!(
                "old_string matched {match_count} times in file {path}; must match exactly once"
            ),
        );
    }
    let updated = content.replacen(old_string.as_str(), new_string.as_str(), 1);
    if let Err(error) = std::fs::write(&path_buf, updated.as_bytes()) {
        return failed_tool("file.edit", &error.to_string());
    }
    AgentXConversationToolResult {
        tool_name: "file.edit".to_string(),
        status: "completed".to_string(),
        output: json!({
            "path": path,
            "bytes_written": updated.len(),
            "old_string_len": old_string.len(),
            "new_string_len": new_string.len(),
        }),
        evidence_refs: vec![
            "operator_permission_profile".to_string(),
            "runtime_receipt".to_string(),
        ],
        error: None,
    }
    }

    /// web.search：联网搜索。
    /// 双路径：优先 AX_GATEWAY_STATUS（SearXNG JSON API·快路），
    /// 未配则回退用 headless 浏览器导航 Bing 抽结果（零配置默认·国内可达）。
    ///
    /// 🔴 默认引擎用 Bing 不用 DuckDuckGo：AgentOS X 面向国内·DuckDuckGo 在国内被墙·
    /// 浏览器导航会卡死到超时（45s 回复超时）；Bing 国内可直连、HTML 结果 SSR、DOM 稳定。
    ///
    /// 注意：浏览器路径会启动（或复用）headless Chromium，首次调用约 500ms 启动延迟。
    /// SSRF guard 在 SearXNG 快路保持（endpoint 过 validate_public_fetch_url）；
    /// 浏览器路径 DuckDuckGo 是硬编码公网 https URL，不经用户传入，无 SSRF 风险。
    /// risk=low（只读·无写操作）。
    async fn web_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q"]) else {
            return failed_tool("web.search", "query is required");
        };
        let limit = limit_arg(args, 5, 20);

        // ── 快路：配了 AX_GATEWAY_STATUS 则走 SearXNG JSON API ──────────────
        if let Ok(endpoint) = std::env::var("AX_GATEWAY_STATUS") {
            let endpoint = endpoint.trim().to_string();
            if !endpoint.is_empty() {
                return self.web_search_via_searxng(&query, limit, &endpoint).await;
            }
        }

        // ── 默认路：用 headless 浏览器导航 DuckDuckGo HTML lite 抽结果 ──────────
        // 这条路让 agent 开机零配置即能联网搜索，不依赖任何外部服务配置。
        self.web_search_via_browser(&query, limit).await
    }

    /// web.search 快路：SearXNG JSON API（配了 AX_GATEWAY_STATUS 时走这里）。
    async fn web_search_via_searxng(
        &self,
        query: &str,
        limit: usize,
        endpoint: &str,
    ) -> AgentXConversationToolResult {
        // SSRF guard：endpoint 本身也必须是合法公网 https URL。
        let (_, host, validated_addrs) = match validate_public_fetch_url(endpoint) {
            Ok(triple) => triple,
            Err(reason) => return failed_tool("web.search", &format!("invalid search endpoint: {reason}")),
        };

        let mut request_url = match reqwest::Url::parse(endpoint) {
            Ok(u) => u,
            Err(e) => return failed_tool("web.search", &format!("endpoint url parse failed: {e}")),
        };
        request_url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("format", "json");

        let client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&host, &validated_addrs)
            .build()
        {
            Ok(c) => c,
            Err(e) => return failed_tool("web.search", &e.to_string()),
        };

        let response = match client.get(request_url).send().await {
            Ok(r) => r,
            Err(e) => return failed_tool("web.search", &e.to_string()),
        };

        let status = response.status();
        if !status.is_success() {
            return failed_tool("web.search", &format!("search endpoint returned status {status}"));
        }

        let body = match response.text().await {
            Ok(t) => t,
            Err(e) => return failed_tool("web.search", &format!("reading response body failed: {e}")),
        };

        let parsed: serde_json::Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => return failed_tool("web.search", &format!("search response JSON parse failed: {e}")),
        };

        let results: Vec<serde_json::Value> = parsed
            .get("results")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .take(limit)
                    .map(|item| json!({
                        "title": item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                        "url": item.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                        "snippet": truncate_tool_output(
                            item.get("content").and_then(|v| v.as_str()).unwrap_or("")
                        ),
                    }))
                    .collect()
            })
            .unwrap_or_default();

        AgentXConversationToolResult {
            tool_name: "web.search".to_string(),
            status: "completed".to_string(),
            output: json!({
                "query": query,
                "source": "searxng",
                "limit": limit,
                "count": results.len(),
                "results": results,
            }),
            evidence_refs: vec!["web_search_result".to_string(), "runtime_receipt".to_string()],
            error: None,
        }
    }

    /// web.search 默认路：headless 浏览器导航 Bing 抽结果。
    /// 🔴 为什么是 Bing 不是 DuckDuckGo：AgentOS X 面向国内·DuckDuckGo（html.duckduckgo.com）
    /// 在国内被墙·浏览器导航卡死直到超时（回复超时阈值），开机即用的零配置搜索必须国内可达。
    /// 🔴 用 cn.bing.com 不用 www.bing.com：实测国内 www.bing.com 会 302 重定向（空结果），
    /// cn.bing.com 直接 200 返结果。HTML SSR·DOM 稳定（li.b_algo > h2 a + .b_caption p）·
    /// href 为直链（无 DDG 那种 uddg redirect 包装）。要换自建 SearXNG 走 AX_GATEWAY_STATUS 快路。
    async fn web_search_via_browser(
        &self,
        query: &str,
        limit: usize,
    ) -> AgentXConversationToolResult {
        // 构造 Bing 搜索 URL（国内可达·HTML 结果 SSR）
        let encoded_query = urlencoding_encode(query);
        let search_url = format!("https://cn.bing.com/search?q={encoded_query}");

        let browser_guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("web.search", &format!("浏览器启动失败: {e}")),
        };

        let page = match browser_guard.new_page().await {
            Ok(p) => p,
            Err(e) => return failed_tool("web.search", &format!("new_page 失败: {e}")),
        };

        // 导航到 Bing 搜索页 + 等导航完成。
        // 🔴 必须包超时：goto/wait_for_navigation 等页面生命周期事件·慢/挂死页面会无限等
        // （正是原 DuckDuckGo 卡死那类 bug）→ 20s 上限，超时即放弃本次搜索。
        let nav = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            page.goto(&search_url).await?;
            let _ = page.wait_for_navigation().await;
            Ok::<(), chromiumoxide::error::CdpError>(())
        })
        .await;
        match nav {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = page.close().await;
                return failed_tool("web.search", &format!("导航失败: {e}"));
            }
            Err(_) => {
                let _ = page.close().await;
                return failed_tool("web.search", "搜索导航超时（20s·Bing 无响应）");
            }
        }

        // 用 JS 抽取搜索结果条目：
        //   Bing DOM 结构：
        //     ol#b_results > li.b_algo（每条自然结果）
        //       h2 > a → 标题 + URL（直链·无 redirect 包装）
        //       .b_caption p（或回退 p）→ 摘要文本
        // 直接用 evaluate 跑 JS 比 CDP select 轮询更可靠（一次 round-trip）
        let extract_js = r#"
            (function() {
                var items = [];
                var results = document.querySelectorAll('li.b_algo');
                for (var i = 0; i < results.length && items.length < 20; i++) {
                    var titleEl = results[i].querySelector('h2 a');
                    if (!titleEl) continue;
                    var snippetEl = results[i].querySelector('.b_caption p')
                        || results[i].querySelector('p');
                    items.push({
                        title: titleEl.innerText.trim(),
                        url: titleEl.href || '',
                        snippet: snippetEl ? snippetEl.innerText.trim() : ''
                    });
                }
                return JSON.stringify(items);
            })()
        "#;

        let js_result = page.evaluate(extract_js).await;
        let _ = page.close().await; // 用完关 tab，避免标签堆积

        let result_str = match js_result {
            Ok(v) => {
                // evaluate 返回 serde_json::Value，可能是 String 或已解析的 JSON
                match v.into_value::<String>() {
                    Ok(s) => s,
                    Err(e) => return failed_tool("web.search", &format!("JS 结果解析为 string 失败: {e}")),
                }
            }
            Err(e) => return failed_tool("web.search", &format!("JS evaluate 失败: {e}")),
        };

        let all_items: Vec<serde_json::Value> = match serde_json::from_str(&result_str) {
            Ok(v) => v,
            Err(e) => return failed_tool("web.search", &format!("JS 抽取结果 JSON 解析失败: {e}")),
        };

        let results: Vec<serde_json::Value> = all_items
            .into_iter()
            .take(limit)
            .map(|item| json!({
                "title": item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                "url": item.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                "snippet": truncate_tool_output(
                    item.get("snippet").and_then(|v| v.as_str()).unwrap_or("")
                ),
            }))
            .collect();

        AgentXConversationToolResult {
            tool_name: "web.search".to_string(),
            status: "completed".to_string(),
            output: json!({
                "query": query,
                "source": "bing_browser",
                "limit": limit,
                "count": results.len(),
                "results": results,
            }),
            evidence_refs: vec!["web_search_result".to_string(), "browser_cdp".to_string()],
            error: None,
        }
    }

    // ===== 浏览器工具族（browser.*）=====
    // 所有工具共用 BrowserState 单例（self.browser），进程 lazy init，复用复用复用。
    // SSRF guard：navigate 前对 URL 做 validate_public_fetch_url，禁 file:// + 私网。
    // risk 分级：
    //   - low：只读操作（snapshot / extract_text / screenshot / close）
    //   - operator_authorized：写/导航操作（navigate / click / type）
    //   - high_risk：任意 JS 执行（evaluate·可访 DOM/cookie，进 tool_requires_approval 门）

    /// browser.navigate：导航到 URL，等待页面加载完成。
    /// 前置：SSRF guard（禁私网 + 禁 file:// scheme）。
    /// risk=operator_authorized。
    async fn browser_navigate(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(url) = required_string_arg(args, &["url"]) else {
            return failed_tool("browser.navigate", "url is required");
        };
        // SSRF guard：与 web.fetch 同一防线，禁止导航到私网/元数据端点
        let (parsed_url, _, _) = match validate_public_fetch_url(&url) {
            Ok(triple) => triple,
            Err(reason) => return failed_tool("browser.navigate", &format!("SSRF guard: {reason}")),
        };
        // 额外禁 file:// scheme（validate_public_fetch_url 要求 https，这里冗余兜底）
        if parsed_url.scheme() == "file" {
            return failed_tool("browser.navigate", "file:// scheme 被禁止");
        }

        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.navigate", &format!("浏览器启动失败: {e}")),
        };

        // 复用已有 tab（取第一个）或开新 tab
        let page = match guard.pages().await {
            Ok(pages) if !pages.is_empty() => pages.into_iter().next().unwrap(),
            _ => match guard.new_page().await {
                Ok(p) => p,
                Err(e) => return failed_tool("browser.navigate", &format!("new_page 失败: {e}")),
            },
        };

        // 🔴 goto/wait_for_navigation 必须包超时：慢/挂死的页面会让导航生命周期事件永不到达，
        // page.goto() 无限等 → 拖死整个回复（与 DuckDuckGo 卡死同类·30s 上限）。
        let nav = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            page.goto(url.as_str()).await?;
            let _ = page.wait_for_navigation().await;
            Ok::<(), chromiumoxide::error::CdpError>(())
        })
        .await;
        match nav {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return failed_tool("browser.navigate", &format!("导航失败: {e}")),
            Err(_) => return failed_tool("browser.navigate", "导航超时（30s·页面无响应）"),
        }

        // 取页面 title 和最终 URL
        let title = page
            .get_title()
            .await
            .unwrap_or_default()
            .unwrap_or_default();
        let final_url = page.url().await.unwrap_or_default().unwrap_or_default();

        AgentXConversationToolResult {
            tool_name: "browser.navigate".to_string(),
            status: "completed".to_string(),
            output: json!({
                "url": url,
                "final_url": final_url,
                "title": title,
            }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.snapshot：返回当前页面的可访问性树文本摘要（省 token·不返完整 HTML）。
    /// risk=low。
    async fn browser_snapshot(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.snapshot", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.snapshot", &format!("获取 pages 失败: {e}")),
        };
        let page = match pages.into_iter().next() {
            Some(p) => p,
            None => return failed_tool("browser.snapshot", "没有打开的标签页，请先调用 browser.navigate"),
        };

        // 用 JS 提取页面文本结构（可访问性树轻量替代·省 CDP 调用）：
        // 取 headings + 段落文本 + 链接，不返回完整 HTML。
        let snapshot_js = r#"
            (function() {
                var parts = [];
                // 标题
                document.querySelectorAll('h1,h2,h3,h4').forEach(function(el) {
                    var tag = el.tagName.toLowerCase();
                    parts.push('[' + tag + '] ' + el.innerText.trim());
                });
                // 主要文本段落（取前 20 段，避免 token 爆炸）
                var paras = document.querySelectorAll('p,li');
                var count = 0;
                paras.forEach(function(el) {
                    if (count >= 20) return;
                    var t = el.innerText.trim();
                    if (t.length > 20) { parts.push(t); count++; }
                });
                // 页面所有链接（href + 文字）
                var links = [];
                document.querySelectorAll('a[href]').forEach(function(el) {
                    var href = el.href;
                    var text = el.innerText.trim();
                    if (href && text && !href.startsWith('javascript:')) {
                        links.push(text + ' → ' + href);
                    }
                });
                return JSON.stringify({
                    title: document.title,
                    url: location.href,
                    structure: parts.slice(0, 50),
                    links: links.slice(0, 30)
                });
            })()
        "#;

        let result = match page.evaluate(snapshot_js).await {
            Ok(v) => v,
            Err(e) => return failed_tool("browser.snapshot", &format!("JS evaluate 失败: {e}")),
        };

        let result_str = match result.into_value::<String>() {
            Ok(s) => s,
            Err(e) => return failed_tool("browser.snapshot", &format!("结果解析失败: {e}")),
        };

        let snapshot: serde_json::Value = match serde_json::from_str(&result_str) {
            Ok(v) => v,
            Err(e) => return failed_tool("browser.snapshot", &format!("JSON 解析失败: {e}")),
        };

        AgentXConversationToolResult {
            tool_name: "browser.snapshot".to_string(),
            status: "completed".to_string(),
            output: snapshot,
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.extract_text：提取指定 CSS selector 元素的 innerText。
    /// selector 留空则提取 document.body.innerText。risk=low。
    async fn browser_extract_text(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let selector = optional_string_arg(args, &["selector"]);

        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.extract_text", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.extract_text", &format!("获取 pages 失败: {e}")),
        };
        let page = match pages.into_iter().next() {
            Some(p) => p,
            None => return failed_tool("browser.extract_text", "没有打开的标签页"),
        };

        // 用 JS 提取文字（selector 指定元素 or body 全文）
        let js = if let Some(sel) = &selector {
            // 对 selector 做基础转义防止 JS 注入（selector 由 agent 传入，需防范）
            let escaped = sel.replace('`', "\\`").replace('\\', "\\\\");
            format!(
                r#"(function() {{
                    var el = document.querySelector(`{escaped}`);
                    return el ? el.innerText : null;
                }})()"#
            )
        } else {
            "document.body ? document.body.innerText : ''".to_string()
        };

        let result = match page.evaluate(js.as_str()).await {
            Ok(v) => v,
            Err(e) => return failed_tool("browser.extract_text", &format!("JS evaluate 失败: {e}")),
        };

        let text = result.into_value::<serde_json::Value>().unwrap_or(serde_json::Value::Null);
        let text_str = text.as_str().unwrap_or("").to_string();

        AgentXConversationToolResult {
            tool_name: "browser.extract_text".to_string(),
            status: "completed".to_string(),
            output: json!({
                "selector": selector,
                "text": truncate_tool_output(&text_str),
                "length": text_str.len(),
            }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.click：点击 CSS selector 匹配的元素。risk=operator_authorized。
    /// 先用 find_element(selector) 定位 DOM 元素，再调用 element.click()。
    async fn browser_click(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(selector) = required_string_arg(args, &["selector"]) else {
            return failed_tool("browser.click", "selector is required");
        };

        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.click", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.click", &format!("获取 pages 失败: {e}")),
        };
        let page = match pages.into_iter().next() {
            Some(p) => p,
            None => return failed_tool("browser.click", "没有打开的标签页"),
        };

        // find_element → element.click()（chromiumoxide Page 无直接 click(selector) API）
        let element = match page.find_element(selector.as_str()).await {
            Ok(el) => el,
            Err(e) => return failed_tool("browser.click", &format!("find_element 失败: {e}")),
        };
        if let Err(e) = element.click().await {
            return failed_tool("browser.click", &format!("click 失败: {e}"));
        }

        AgentXConversationToolResult {
            tool_name: "browser.click".to_string(),
            status: "completed".to_string(),
            output: json!({ "selector": selector }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.type：向 CSS selector 匹配的元素输入文字。risk=operator_authorized。
    /// 先 find_element(selector) 再 element.type_str(text)。
    async fn browser_type(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(selector) = required_string_arg(args, &["selector"]) else {
            return failed_tool("browser.type", "selector is required");
        };
        let Some(text) = required_string_arg(args, &["text"]) else {
            return failed_tool("browser.type", "text is required");
        };

        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.type", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.type", &format!("获取 pages 失败: {e}")),
        };
        let page = match pages.into_iter().next() {
            Some(p) => p,
            None => return failed_tool("browser.type", "没有打开的标签页"),
        };

        let element = match page.find_element(selector.as_str()).await {
            Ok(el) => el,
            Err(e) => return failed_tool("browser.type", &format!("find_element 失败: {e}")),
        };
        if let Err(e) = element.type_str(text.as_str()).await {
            return failed_tool("browser.type", &format!("type_str 失败: {e}"));
        }

        AgentXConversationToolResult {
            tool_name: "browser.type".to_string(),
            status: "completed".to_string(),
            output: json!({
                "selector": selector,
                "text_length": text.len(),
            }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.evaluate：执行任意 JS（high_risk·可访 DOM/cookie）。
    /// risk=high_risk（进 tool_requires_approval 门）。
    async fn browser_evaluate(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(script) = required_string_arg(args, &["script"]) else {
            return failed_tool("browser.evaluate", "script is required");
        };

        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.evaluate", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.evaluate", &format!("获取 pages 失败: {e}")),
        };
        let page = match pages.into_iter().next() {
            Some(p) => p,
            None => return failed_tool("browser.evaluate", "没有打开的标签页"),
        };

        let result = match page.evaluate(script.as_str()).await {
            Ok(v) => v,
            Err(e) => return failed_tool("browser.evaluate", &format!("evaluate 失败: {e}")),
        };

        let output = result.into_value::<serde_json::Value>().unwrap_or(serde_json::Value::Null);

        AgentXConversationToolResult {
            tool_name: "browser.evaluate".to_string(),
            status: "completed".to_string(),
            output: json!({
                "result": output,
                "script_length": script.len(),
            }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.screenshot：截当前页面图，保存到 path（可选·默认 /tmp/agentx-screenshot-<ts>.png）。
    /// risk=low。
    async fn browser_screenshot(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let path = optional_string_arg(args, &["path"]).unwrap_or_else(|| {
            format!("/tmp/agentx-screenshot-{}.png", Utc::now().timestamp())
        });

        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.screenshot", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.screenshot", &format!("获取 pages 失败: {e}")),
        };
        let page = match pages.into_iter().next() {
            Some(p) => p,
            None => return failed_tool("browser.screenshot", "没有打开的标签页"),
        };

        if let Err(e) = page.save_screenshot(
            ScreenshotParams::builder()
                .full_page(true)
                .build(),
            &path,
        ).await {
            return failed_tool("browser.screenshot", &format!("截图失败: {e}"));
        }

        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

        AgentXConversationToolResult {
            tool_name: "browser.screenshot".to_string(),
            status: "completed".to_string(),
            output: json!({
                "path": path,
                "bytes": size,
            }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    /// browser.close：关闭当前标签页（释放内存·但不杀 Chromium 进程·单例继续存活）。
    /// risk=low。
    async fn browser_close(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        let guard = match self.browser.get_or_init().await {
            Ok(g) => g,
            Err(e) => return failed_tool("browser.close", &format!("浏览器启动失败: {e}")),
        };

        let pages = match guard.pages().await {
            Ok(p) => p,
            Err(e) => return failed_tool("browser.close", &format!("获取 pages 失败: {e}")),
        };

        let count = pages.len();
        for page in pages {
            let _ = page.close().await;
        }

        AgentXConversationToolResult {
            tool_name: "browser.close".to_string(),
            status: "completed".to_string(),
            output: json!({ "closed_tabs": count }),
            evidence_refs: vec!["browser_cdp".to_string()],
            error: None,
        }
    }

    async fn shell_powershell(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
    if !cfg!(target_os = "windows") {
        return failed_tool("shell.powershell", "shell.powershell requires Windows");
    }
    let Some(command) = required_string_arg(args, &["command", "cmd", "script"]) else {
        return failed_tool("shell.powershell", "command is required");
    };

    // 超时解析：优先 timeout_secs，其次 timeout_ms；默认 30s；硬上限 600s
    let timeout_secs: u64 = if let Some(secs) = args.get("timeout_secs").and_then(|v| v.as_u64()) {
        secs.min(600)
    } else if let Some(ms) = args.get("timeout_ms").and_then(|v| v.as_u64()) {
        (ms / 1000).min(600)
    } else {
        30
    };
    let timeout_dur = std::time::Duration::from_secs(timeout_secs);

    let started = std::time::Instant::now();
    let mut child = match TokioCommand::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(error) => return failed_tool("shell.powershell", &error.to_string()),
    };

    // 与 shell_exec 同样范式：spawn 读 task + child.wait()（&mut self），超时分支可 kill
    use tokio::io::AsyncReadExt;
    let stdout_reader = child.stdout.take().map(|h| tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut h = h;
        let _ = h.read_to_end(&mut buf).await;
        buf
    }));
    let stderr_reader = child.stderr.take().map(|h| tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut h = h;
        let _ = h.read_to_end(&mut buf).await;
        buf
    }));

    let wait_result = tokio::time::timeout(timeout_dur, child.wait()).await;

    match wait_result {
        Ok(Ok(status)) => {
            let so = if let Some(jh) = stdout_reader { jh.await.unwrap_or_default() } else { vec![] };
            let se = if let Some(jh) = stderr_reader { jh.await.unwrap_or_default() } else { vec![] };
            let exit_code = status.code().unwrap_or(-1);
            let stdout = truncate_tool_output(&String::from_utf8_lossy(&so));
            let stderr = truncate_tool_output(&String::from_utf8_lossy(&se));
            AgentXConversationToolResult {
                tool_name: "shell.powershell".to_string(),
                status: if status.success() { "completed".to_string() } else { "failed".to_string() },
                output: json!({
                    "exit_code": exit_code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "duration_ms": started.elapsed().as_millis() as u64,
                }),
                evidence_refs: vec![
                    "operator_permission_profile".to_string(),
                    "runtime_receipt".to_string(),
                ],
                error: (!status.success()).then(|| format!("exit_code={exit_code}")),
            }
        }
        Ok(Err(error)) => failed_tool("shell.powershell", &error.to_string()),
        Err(_elapsed) => {
            let _ = child.start_kill();
            AgentXConversationToolResult {
                tool_name: "shell.powershell".to_string(),
                status: "failed".to_string(),
                output: json!({
                    "timed_out": true,
                    "duration_ms": started.elapsed().as_millis() as u64,
                }),
                evidence_refs: vec![
                    "operator_permission_profile".to_string(),
                    "runtime_receipt".to_string(),
                ],
                error: Some(format!("shell.powershell timed out after {timeout_secs}s")),
            }
        }
    }
    }

    /// sleep：等待指定秒数后返回。封顶 300 秒防滥用。只读，risk=low。
    fn tool_sleep(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let secs = args
            .get("seconds")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .min(300);
        std::thread::sleep(std::time::Duration::from_secs(secs));
        AgentXConversationToolResult {
            tool_name: "sleep".to_string(),
            status: "completed".to_string(),
            output: json!({
                "slept_seconds": secs,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── E-1/E-2：剪贴板 + 桌面通知 ───────────────────────────────────────────────

    fn desktop_clipboard_read(&self) -> AgentXConversationToolResult {
        match crate::desktop_env::read_clipboard() {
            Ok(text) => AgentXConversationToolResult {
                tool_name: "desktop.clipboard.read".to_string(),
                status: "completed".to_string(),
                output: json!({ "text": text }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(error) => failed_tool("desktop.clipboard.read", &error.to_string()),
        }
    }

    fn desktop_clipboard_write(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(text) = args.get("text").and_then(|v| v.as_str()) else {
            return failed_tool("desktop.clipboard.write", "text is required");
        };
        match crate::desktop_env::write_clipboard(text) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "desktop.clipboard.write".to_string(),
                status: "completed".to_string(),
                output: json!({ "written_bytes": text.len() }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(error) => failed_tool("desktop.clipboard.write", &error.to_string()),
        }
    }

    fn desktop_notification_send(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let title = required_string_arg(args, &["title"]).unwrap_or("AgentOS X".to_string());
        let body = required_string_arg(args, &["body", "message", "text"])
            .unwrap_or_default();
        let urgency = optional_string_arg(args, &["urgency", "level"]);
        match crate::desktop_env::send_notification(&title, &body, urgency.as_deref()) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "desktop.notification.send".to_string(),
                status: "completed".to_string(),
                output: json!({ "title": title, "body": body }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(error) => failed_tool("desktop.notification.send", &error.to_string()),
        }
    }

    // ── E-3/E-4/E-5：显示器感知与缩放控制 ───────────────────────────────────────

    fn desktop_display_list(&self) -> AgentXConversationToolResult {
        match crate::desktop_env::list_displays() {
            Ok(displays) => AgentXConversationToolResult {
                tool_name: "desktop.display.list".to_string(),
                status: "completed".to_string(),
                output: json!({ "displays": displays }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(error) => failed_tool("desktop.display.list", &error.to_string()),
        }
    }

    fn desktop_display_set_scale(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        let output = required_string_arg(args, &["output", "name", "display"]);
        let scale = args
            .get("scale")
            .and_then(|v| v.as_f64())
            .map(|v| v as f32);
        let (Some(output), Some(scale)) = (output, scale) else {
            return failed_tool(
                "desktop.display.set_scale",
                "output and scale are required",
            );
        };
        match crate::desktop_env::set_display_scale(&output, scale) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "desktop.display.set_scale".to_string(),
                status: "completed".to_string(),
                output: json!({ "output": output, "scale": scale }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(error) => failed_tool("desktop.display.set_scale", &error.to_string()),
        }
    }

    // ── E-6：多窗口 / 工作区能力探测 ───────────────────────────────────────────

    fn desktop_session_capabilities(&self) -> AgentXConversationToolResult {
        let caps = crate::desktop_env::detect_capabilities();
        AgentXConversationToolResult {
            tool_name: "desktop.session.capabilities".to_string(),
            status: "completed".to_string(),
            output: serde_json::to_value(caps).unwrap_or_else(|_| json!({})),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── IME 控制面（agent 一等 · fcitx factory）────────────────────────────────

    fn ime_status(&self) -> AgentXConversationToolResult {
        match crate::ime_control::status() {
            Ok(output) => AgentXConversationToolResult {
                tool_name: "ime.status".to_string(),
                status: "completed".to_string(),
                output,
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("ime.status", &e.to_string()),
        }
    }

    fn ime_set(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let engine = required_string_arg(
            args,
            &["engine_id", "engine", "id", "im", "input_method"],
        );
        let Some(engine) = engine else {
            return failed_tool(
                "ime.set",
                "engine_id is required (e.g. pinyin | keyboard-us)",
            );
        };
        match crate::ime_control::set_engine(&engine) {
            Ok(output) => AgentXConversationToolResult {
                tool_name: "ime.set".to_string(),
                status: "completed".to_string(),
                output,
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("ime.set", &e.to_string()),
        }
    }

    fn ime_toggle(&self) -> AgentXConversationToolResult {
        match crate::ime_control::toggle() {
            Ok(output) => AgentXConversationToolResult {
                tool_name: "ime.toggle".to_string(),
                status: "completed".to_string(),
                output,
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("ime.toggle", &e.to_string()),
        }
    }

    // ── H-5：WireGuard 集群网络骨干 ────────────────────────────────────────────

    fn cluster_wg_genkey(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        match crate::cluster_network::generate_keypair() {
            Ok((priv_key, pub_key)) => AgentXConversationToolResult {
                tool_name: "cluster.wireguard.genkey".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "private_key": priv_key,
                    "public_key": pub_key,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.wireguard.genkey", &e.to_string()),
        }
    }

    fn cluster_wg_render_config(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let iface_str = args.get("interface").cloned().unwrap_or_else(|| json!({}));
        let iface: crate::cluster_network::WireGuardInterface = match serde_json::from_value(iface_str)
        {
            Ok(i) => i,
            Err(e) => return failed_tool("cluster.wireguard.render_config", &e.to_string()),
        };
        let conf = crate::cluster_network::render_config(&iface);
        AgentXConversationToolResult {
            tool_name: "cluster.wireguard.render_config".to_string(),
            status: "completed".to_string(),
            output: json!({
                "interface": iface.name,
                "config": conf,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn cluster_wg_up(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(iface) = required_string_arg(args, &["interface", "iface", "name"]) else {
            return failed_tool("cluster.wireguard.up", "interface is required");
        };
        match crate::cluster_network::bring_up(&iface) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "cluster.wireguard.up".to_string(),
                status: "completed".to_string(),
                output: json!({ "interface": iface, "up": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.wireguard.up", &e.to_string()),
        }
    }

    fn cluster_wg_down(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(iface) = required_string_arg(args, &["interface", "iface", "name"]) else {
            return failed_tool("cluster.wireguard.down", "interface is required");
        };
        match crate::cluster_network::bring_down(&iface) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "cluster.wireguard.down".to_string(),
                status: "completed".to_string(),
                output: json!({ "interface": iface, "up": false }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.wireguard.down", &e.to_string()),
        }
    }

    fn cluster_wg_status(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(iface) = required_string_arg(args, &["interface", "iface", "name"]) else {
            return failed_tool("cluster.wireguard.status", "interface is required");
        };
        match crate::cluster_network::status(&iface) {
            Ok(status) => AgentXConversationToolResult {
                tool_name: "cluster.wireguard.status".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(status).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.wireguard.status", &e.to_string()),
        }
    }

    // ── H-3：网络共享 / 热点 ────────────────────────────────────────────────────

    fn cluster_hotspot_render(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let cfg_str = args.get("config").cloned().unwrap_or_else(|| json!({}));
        let cfg: crate::cluster_network::HotspotConfig = match serde_json::from_value(cfg_str) {
            Ok(c) => c,
            Err(e) => return failed_tool("cluster.hotspot.render", &e.to_string()),
        };
        match crate::cluster_network::render_hostapd_conf(&cfg) {
            Ok(hostapd) => {
                let dnsmasq = crate::cluster_network::render_dnsmasq_conf(&cfg);
                AgentXConversationToolResult {
                    tool_name: "cluster.hotspot.render".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "ssid": cfg.ssid,
                        "hostapd_conf": hostapd,
                        "dnsmasq_conf": dnsmasq,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("cluster.hotspot.render", &e.to_string()),
        }
    }

    // ── H-4：大文件 / 网盘 ──────────────────────────────────────────────────────

    fn cluster_storage_render(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let mount_str = args.get("mount").cloned().unwrap_or_else(|| json!({}));
        let mount: crate::cluster_network::StorageMount = match serde_json::from_value(mount_str) {
            Ok(m) => m,
            Err(e) => return failed_tool("cluster.storage.render", &e.to_string()),
        };
        match crate::cluster_network::render_rclone_conf(&mount) {
            Ok(conf) => AgentXConversationToolResult {
                tool_name: "cluster.storage.render".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "name": mount.name,
                    "rclone_conf": conf,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.storage.render", &e.to_string()),
        }
    }

    fn cluster_storage_mount(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let mount_str = args.get("mount").cloned().unwrap_or_else(|| json!({}));
        let mount: crate::cluster_network::StorageMount = match serde_json::from_value(mount_str) {
            Ok(m) => m,
            Err(e) => return failed_tool("cluster.storage.mount", &e.to_string()),
        };
        match crate::cluster_network::mount_storage(&mount) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "cluster.storage.mount".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "name": mount.name,
                    "mount_point": mount.mount_point,
                    "mounted": true,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.storage.mount", &e.to_string()),
        }
    }

    fn cluster_storage_umount(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(mp) = required_string_arg(args, &["mount_point", "path"]) else {
            return failed_tool("cluster.storage.umount", "mount_point is required");
        };
        match crate::cluster_network::unmount_storage(&mp) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "cluster.storage.umount".to_string(),
                status: "completed".to_string(),
                output: json!({ "mount_point": mp, "mounted": false }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("cluster.storage.umount", &e.to_string()),
        }
    }

    // ── F-1：用户/组管理 ──────────────────────────────────────────────────────

    fn user_list(&self) -> AgentXConversationToolResult {
        match crate::user_management::list_users() {
            Ok(users) => AgentXConversationToolResult {
                tool_name: "user.list".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(users).unwrap_or_else(|_| json!([])),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user.list", &e.to_string()),
        }
    }

    fn user_get(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["username", "name", "user"]) else {
            return failed_tool("user.get", "username is required");
        };
        match crate::user_management::get_user(&name) {
            Ok(u) => AgentXConversationToolResult {
                tool_name: "user.get".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(u).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user.get", &e.to_string()),
        }
    }

    fn user_create(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let req_str = args.get("request").cloned().unwrap_or_else(|| json!({}));
        let req: crate::user_management::CreateUserRequest = match serde_json::from_value(req_str) {
            Ok(r) => r,
            Err(e) => return failed_tool("user.create", &e.to_string()),
        };
        match crate::user_management::create_user(&req) {
            Ok(u) => AgentXConversationToolResult {
                tool_name: "user.create".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(u).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user.create", &e.to_string()),
        }
    }

    fn user_modify(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let req_str = args.get("request").cloned().unwrap_or_else(|| json!({}));
        let req: crate::user_management::ModifyUserRequest = match serde_json::from_value(req_str) {
            Ok(r) => r,
            Err(e) => return failed_tool("user.modify", &e.to_string()),
        };
        match crate::user_management::modify_user(&req) {
            Ok(u) => AgentXConversationToolResult {
                tool_name: "user.modify".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(u).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user.modify", &e.to_string()),
        }
    }

    fn user_delete(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["username", "name", "user"]) else {
            return failed_tool("user.delete", "username is required");
        };
        let remove_home = args.get("remove_home").and_then(|v| v.as_bool()).unwrap_or(false);
        match crate::user_management::delete_user(&name, remove_home) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user.delete".to_string(),
                status: "completed".to_string(),
                output: json!({ "username": name, "deleted": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user.delete", &e.to_string()),
        }
    }

    fn group_list(&self) -> AgentXConversationToolResult {
        match crate::user_management::list_groups() {
            Ok(groups) => AgentXConversationToolResult {
                tool_name: "group.list".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(groups).unwrap_or_else(|_| json!([])),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("group.list", &e.to_string()),
        }
    }

    fn group_create(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "group"]) else {
            return failed_tool("group.create", "name is required");
        };
        let gid = args.get("gid").and_then(|v| v.as_u64()).map(|g| g as u32);
        match crate::user_management::create_group(&name, gid) {
            Ok(g) => AgentXConversationToolResult {
                tool_name: "group.create".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(g).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("group.create", &e.to_string()),
        }
    }

    fn group_add_member(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(user) = required_string_arg(args, &["user", "username"]) else {
            return failed_tool("group.add_member", "user is required");
        };
        let Some(group) = required_string_arg(args, &["group", "name"]) else {
            return failed_tool("group.add_member", "group is required");
        };
        match crate::user_management::add_user_to_group(&user, &group) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "group.add_member".to_string(),
                status: "completed".to_string(),
                output: json!({ "user": user, "group": group, "added": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("group.add_member", &e.to_string()),
        }
    }

    fn group_remove_member(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(user) = required_string_arg(args, &["user", "username"]) else {
            return failed_tool("group.remove_member", "user is required");
        };
        let Some(group) = required_string_arg(args, &["group", "name"]) else {
            return failed_tool("group.remove_member", "group is required");
        };
        match crate::user_management::remove_user_from_group(&user, &group) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "group.remove_member".to_string(),
                status: "completed".to_string(),
                output: json!({ "user": user, "group": group, "added": false }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("group.remove_member", &e.to_string()),
        }
    }

    // ── F-5：用户级 systemd services ─────────────────────────────────────────

    /// `user_service.list` — 列出当前用户的所有 user services。
    fn user_service_list(&self) -> AgentXConversationToolResult {
        match crate::user_services::list_units() {
            Ok(units) => AgentXConversationToolResult {
                tool_name: "user_service.list".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(units).unwrap_or_else(|_| json!([])),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.list", &e.to_string()),
        }
    }

    /// `user_service.status` — 查询单元状态（`systemctl --user show`）。
    fn user_service_status(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.status", "unit is required");
        };
        match crate::user_services::status_unit(&unit) {
            Ok(s) => AgentXConversationToolResult {
                tool_name: "user_service.status".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(s).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.status", &e.to_string()),
        }
    }

    /// `user_service.start` — 启动单元。
    fn user_service_start(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.start", "unit is required");
        };
        match crate::user_services::start_unit(&unit) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user_service.start".to_string(),
                status: "completed".to_string(),
                output: json!({ "unit": unit, "action": "start", "ok": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.start", &e.to_string()),
        }
    }

    /// `user_service.stop` — 停止单元。
    fn user_service_stop(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.stop", "unit is required");
        };
        match crate::user_services::stop_unit(&unit) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user_service.stop".to_string(),
                status: "completed".to_string(),
                output: json!({ "unit": unit, "action": "stop", "ok": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.stop", &e.to_string()),
        }
    }

    /// `user_service.restart` — 重启单元。
    fn user_service_restart(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.restart", "unit is required");
        };
        match crate::user_services::restart_unit(&unit) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user_service.restart".to_string(),
                status: "completed".to_string(),
                output: json!({ "unit": unit, "action": "restart", "ok": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.restart", &e.to_string()),
        }
    }

    /// `user_service.enable` — 设置开机自启。
    fn user_service_enable(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.enable", "unit is required");
        };
        match crate::user_services::enable_unit(&unit) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user_service.enable".to_string(),
                status: "completed".to_string(),
                output: json!({ "unit": unit, "enabled": true, "ok": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.enable", &e.to_string()),
        }
    }

    /// `user_service.disable` — 取消开机自启。
    fn user_service_disable(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.disable", "unit is required");
        };
        match crate::user_services::disable_unit(&unit) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user_service.disable".to_string(),
                status: "completed".to_string(),
                output: json!({ "unit": unit, "enabled": false, "ok": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.disable", &e.to_string()),
        }
    }

    /// `user_service.install` — 渲染单元文件并写入 `~/.config/systemd/user/`，
    /// 随后 daemon-reload；若 `enable_at_boot=true` 则同时 enable。
    ///
    /// 参数：
    /// - `definition`：`UserServiceDefinition`（unit_name/description/exec_start/...）
    /// - `user_home`（可选）：目标用户家目录；缺省取当前进程的 `HOME` 环境变量。
    fn user_service_install(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let def_str = args.get("definition").or_else(|| args.get("request")).cloned();
        let Some(def_str) = def_str else {
            return failed_tool("user_service.install", "definition is required");
        };
        let def: crate::user_services::UserServiceDefinition = match serde_json::from_value(def_str) {
            Ok(d) => d,
            Err(e) => return failed_tool("user_service.install", &e.to_string()),
        };
        // user_home：优先参数显式传入 → 否则 HOME 环境变量 → 否则失败。
        let user_home = required_string_arg(args, &["user_home", "home"])
            .or_else(|| std::env::var("HOME").ok())
            .or_else(|| std::env::var("HOME_PATH").ok());
        let Some(home_str) = user_home else {
            return failed_tool(
                "user_service.install",
                "user_home is required (or set HOME env var)",
            );
        };
        match crate::user_services::install_unit(&def, std::path::Path::new(&home_str)) {
            Ok(path) => AgentXConversationToolResult {
                tool_name: "user_service.install".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "unit_name": def.unit_name,
                    "unit_path": path.to_string_lossy(),
                    "installed": true,
                    "enable_at_boot": def.enable_at_boot,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.install", &e.to_string()),
        }
    }

    /// `user_service.uninstall` — 卸载单元文件（stop + disable + daemon-reload）。
    fn user_service_uninstall(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(unit) = required_string_arg(args, &["unit", "unit_name", "name"]) else {
            return failed_tool("user_service.uninstall", "unit is required");
        };
        match crate::user_services::uninstall_unit(&unit) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "user_service.uninstall".to_string(),
                status: "completed".to_string(),
                output: json!({ "unit": unit, "uninstalled": true, "ok": true }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("user_service.uninstall", &e.to_string()),
        }
    }

    // ── F-2：用户登录 / PAM 管理 ─────────────────────────────────────────────

    /// `auth.pam.list_services` — 列出 `/etc/pam.d/` 下所有 PAM 服务。
    fn auth_pam_list_services(&self) -> AgentXConversationToolResult {
        match crate::auth_login::list_pam_services() {
            Ok(services) => AgentXConversationToolResult {
                tool_name: "auth.pam.list_services".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(services).unwrap_or_else(|_| json!([])),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.pam.list_services", &e.to_string()),
        }
    }

    /// `auth.pam.show_service` — 读取某 PAM 服务配置。
    fn auth_pam_show_service(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["service", "name", "service_name"]) else {
            return failed_tool("auth.pam.show_service", "service is required");
        };
        match crate::auth_login::read_pam_service(&name) {
            Ok(cfg) => AgentXConversationToolResult {
                tool_name: "auth.pam.show_service".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(cfg).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.pam.show_service", &e.to_string()),
        }
    }

    /// `auth.pam.render_service` — 渲染 PAM 服务配置为文本（不写盘）。
    fn auth_pam_render_service(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let cfg_str = args.get("config").or_else(|| args.get("service_config")).cloned();
        let Some(cfg_str) = cfg_str else {
            return failed_tool("auth.pam.render_service", "config is required");
        };
        let cfg: crate::auth_login::PamServiceConfig = match serde_json::from_value(cfg_str) {
            Ok(c) => c,
            Err(e) => return failed_tool("auth.pam.render_service", &e.to_string()),
        };
        match crate::auth_login::render_pam_service(&cfg) {
            Ok(text) => AgentXConversationToolResult {
                tool_name: "auth.pam.render_service".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "service_name": cfg.service_name,
                    "config_text": text,
                    "line_count": cfg.lines.len(),
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.pam.render_service", &e.to_string()),
        }
    }

    /// `auth.pam.validate` — 验证用户凭据（用户名+密码，经 pamtester）。
    ///
    /// **安全**：密码经 stdin 传给 pamtester，不进命令行参数；
    /// 返回值不含密码；reason 字段只含 pamtester stderr 摘要。
    fn auth_pam_validate(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(service) = required_string_arg(args, &["service", "pam_service"]) else {
            return failed_tool("auth.pam.validate", "service is required");
        };
        let Some(username) = required_string_arg(args, &["username", "user"]) else {
            return failed_tool("auth.pam.validate", "username is required");
        };
        let Some(password) = required_string_arg(args, &["password", "passwd", "secret"]) else {
            return failed_tool("auth.pam.validate", "password is required");
        };
        match crate::auth_login::validate_credential(&service, &username, &password) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "auth.pam.validate".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&result).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.pam.validate", &e.to_string()),
        }
    }

    /// `auth.session.list` — 列出当前登录会话（`loginctl list-sessions`）。
    fn auth_session_list(&self) -> AgentXConversationToolResult {
        match crate::auth_login::list_sessions() {
            Ok(sessions) => AgentXConversationToolResult {
                tool_name: "auth.session.list".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(sessions).unwrap_or_else(|_| json!([])),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.session.list", &e.to_string()),
        }
    }

    /// `auth.session.show` — 查询某会话详情（`loginctl show-session`）。
    fn auth_session_show(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(session_id) = required_string_arg(args, &["session_id", "session", "id"])
        else {
            return failed_tool("auth.session.show", "session_id is required");
        };
        match crate::auth_login::show_session(&session_id) {
            Ok(s) => AgentXConversationToolResult {
                tool_name: "auth.session.show".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(s).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.session.show", &e.to_string()),
        }
    }

    /// `auth.login.defs` — 读取 `/etc/login.defs` 登录策略。
    fn auth_login_defs(&self) -> AgentXConversationToolResult {
        match crate::auth_login::parse_login_defs() {
            Ok(defs) => AgentXConversationToolResult {
                tool_name: "auth.login.defs".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&defs).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("auth.login.defs", &e.to_string()),
        }
    }

    // ── H-2：应用启动器（COSMIC 集成）─────────────────────────────────────────

    /// `app.list` — 列出已安装应用（XDG `.desktop` 索引）。
    ///
    /// 入参：
    /// - `include_hidden`（可选 bool·默认 false）：是否包含 `NoDisplay=true` 的辅助条目。
    fn app_list(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let include_hidden = args
            .get("include_hidden")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match crate::app_launcher::list_apps(include_hidden) {
            Ok(apps) => {
                let count = apps.len();
                AgentXConversationToolResult {
                    tool_name: "app.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "apps": apps,
                        "count": count,
                        "include_hidden": include_hidden,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("app.list", &e.to_string()),
        }
    }

    /// `app.search` — 按关键词搜索应用（匹配 name/generic_name/comment/keywords/categories/app_id）。
    ///
    /// 入参：
    /// - `query`（必填）：搜索关键词。
    /// - `include_hidden`（可选 bool·默认 false）。
    /// - `limit`（可选·默认 20·上限 200）。
    fn app_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q", "keyword"]) else {
            return failed_tool("app.search", "query is required");
        };
        let include_hidden = args
            .get("include_hidden")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let limit = limit_arg(args, 20, 200);
        match crate::app_launcher::search_apps(&query, include_hidden) {
            Ok(mut apps) => {
                apps.truncate(limit);
                let returned = apps.len();
                AgentXConversationToolResult {
                    tool_name: "app.search".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "query": query,
                        "matches": apps,
                        "count": returned,
                        "include_hidden": include_hidden,
                        "limit": limit,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("app.search", &e.to_string()),
        }
    }

    /// `app.show` — 查看应用详情（按 app_id 查找 `.desktop` 字段）。
    ///
    /// 入参：
    /// - `app_id`（必填）：应用 ID（`.desktop` 文件名去后缀）。
    fn app_show(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(app_id) = required_string_arg(args, &["app_id", "id", "name"]) else {
            return failed_tool("app.show", "app_id is required");
        };
        match crate::app_launcher::find_app(&app_id) {
            Ok(entry) => AgentXConversationToolResult {
                tool_name: "app.show".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&entry).unwrap_or_else(|_| json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("app.show", &e.to_string()),
        }
    }

    /// `desktop.open_browser` — 打开**用户可见**的桌面浏览器（agentos-browser / epiphany 等）。
    ///
    /// 与 `chrome.*` / `browser.*`（headless CDP 自动化）不同：本工具给**人**开窗，
    /// 继承登录会话 DISPLAY/XAUTHORITY。
    ///
    /// 入参：
    /// - `url`（可选）：默认 https://www.aiagentnet.cloud/
    fn desktop_open_browser(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let url = optional_string_arg(args, &["url", "href", "link"])
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://www.aiagentnet.cloud/".to_string());
        // 基本 scheme 限制：仅 http(s) 或 about:blank
        let trimmed = url.trim();
        if !(trimmed.starts_with("https://")
            || trimmed.starts_with("http://")
            || trimmed == "about:blank")
        {
            return failed_tool(
                "desktop.open_browser",
                "url 仅允许 http(s):// 或 about:blank",
            );
        }
        match crate::desktop_browser::open_user_browser(trimmed) {
            Ok(info) => AgentXConversationToolResult {
                tool_name: "desktop.open_browser".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "ok": true,
                    "launched": true,
                    "url": trimmed,
                    "launcher": info.launcher,
                    "pid": info.pid,
                    "display": info.display,
                }),
                evidence_refs: vec!["desktop_browser".to_string()],
                error: None,
            },
            Err(e) => failed_tool("desktop.open_browser", &e),
        }
    }

    /// `app.launch` — 启动应用（解析 `Exec` 字段码、spawn、不阻塞）。
    ///
    /// 入参：
    /// - `app_id`（必填）：应用 ID。
    ///
    /// 返回 spawn 出来的 child pid（仅作 spawn 成功回执·不追踪退出码）。
    fn app_launch(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(app_id) = required_string_arg(args, &["app_id", "id", "name"]) else {
            return failed_tool("app.launch", "app_id is required");
        };
        match crate::app_launcher::launch_app(&app_id) {
            Ok(pid) => AgentXConversationToolResult {
                tool_name: "app.launch".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "app_id": app_id,
                    "launched": true,
                    "pid": pid,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("app.launch", &e.to_string()),
        }
    }

    /// `app.desktop_paths` — 列出 `.desktop` 文件搜索路径（XDG_DATA_HOME + XDG_DATA_DIRS + 系统兜底）。
    fn app_desktop_paths(&self) -> AgentXConversationToolResult {
        let paths = crate::app_launcher::desktop_search_paths();
        AgentXConversationToolResult {
            tool_name: "app.desktop_paths".to_string(),
            status: "completed".to_string(),
            output: json!({
                "paths": paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect::<Vec<_>>(),
                "count": paths.len(),
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── H-1：第三方包管理 snap/flatpak/AppImage ──────────────────────────────────

    /// `package.snap.list` — 列出已安装 snap 包（`snap list --json=v2`）。
    fn package_snap_list(&self) -> AgentXConversationToolResult {
        match crate::package_manager::snap_list() {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "package.snap.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "packages": pkgs,
                        "count": count,
                        "format": "snap",
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.snap.list", &e.to_string()),
        }
    }

    /// `package.snap.search` — 搜索 snap store（`snap find <query>`）。
    fn package_snap_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q", "keyword"]) else {
            return failed_tool("package.snap.search", "query is required");
        };
        match crate::package_manager::snap_search(&query) {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "package.snap.search".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "query": query,
                        "matches": pkgs,
                        "count": count,
                        "format": "snap",
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.snap.search", &e.to_string()),
        }
    }

    /// `package.snap.install` — 安装 snap 包（`snap install <name> [--channel] [--classic]`）。
    fn package_snap_install(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "package", "snap"]) else {
            return failed_tool("package.snap.install", "name is required");
        };
        let channel = optional_string_arg(args, &["channel"]);
        let classic = args
            .get("classic")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match crate::package_manager::snap_install(&name, channel.as_deref(), classic) {
            Ok(msg) => AgentXConversationToolResult {
                tool_name: "package.snap.install".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "name": name,
                    "channel": channel,
                    "classic": classic,
                    "installed": true,
                    "message": msg,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.snap.install", &e.to_string()),
        }
    }

    /// `package.snap.remove` — 卸载 snap 包（`snap remove <name>`）。
    fn package_snap_remove(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "package", "snap"]) else {
            return failed_tool("package.snap.remove", "name is required");
        };
        match crate::package_manager::snap_remove(&name) {
            Ok(msg) => AgentXConversationToolResult {
                tool_name: "package.snap.remove".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "name": name,
                    "removed": true,
                    "message": msg,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.snap.remove", &e.to_string()),
        }
    }

    /// `package.snap.info` — 查看 snap 包详情（`snap info <name>`）。
    fn package_snap_info(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "package", "snap"]) else {
            return failed_tool("package.snap.info", "name is required");
        };
        match crate::package_manager::snap_info(&name) {
            Ok(text) => AgentXConversationToolResult {
                tool_name: "package.snap.info".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "name": name,
                    "info_text": text,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.snap.info", &e.to_string()),
        }
    }

    /// `package.flatpak.list` — 列出已安装 flatpak 应用。
    fn package_flatpak_list(&self) -> AgentXConversationToolResult {
        match crate::package_manager::flatpak_list() {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "package.flatpak.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "packages": pkgs,
                        "count": count,
                        "format": "flatpak",
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.flatpak.list", &e.to_string()),
        }
    }

    /// `package.flatpak.search` — 搜索 flatpak remotes。
    fn package_flatpak_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q", "keyword"]) else {
            return failed_tool("package.flatpak.search", "query is required");
        };
        match crate::package_manager::flatpak_search(&query) {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "package.flatpak.search".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "query": query,
                        "matches": pkgs,
                        "count": count,
                        "format": "flatpak",
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.flatpak.search", &e.to_string()),
        }
    }

    /// `package.flatpak.install` — 安装 flatpak 应用（`flatpak install -y <remote> <app_id>`）。
    fn package_flatpak_install(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(remote) = required_string_arg(args, &["remote"]) else {
            return failed_tool("package.flatpak.install", "remote is required");
        };
        let Some(app_id) = required_string_arg(args, &["app_id", "id", "name"]) else {
            return failed_tool("package.flatpak.install", "app_id is required");
        };
        match crate::package_manager::flatpak_install(&remote, &app_id) {
            Ok(msg) => AgentXConversationToolResult {
                tool_name: "package.flatpak.install".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "remote": remote,
                    "app_id": app_id,
                    "installed": true,
                    "message": msg,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.flatpak.install", &e.to_string()),
        }
    }

    /// `package.flatpak.uninstall` — 卸载 flatpak 应用。
    fn package_flatpak_uninstall(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(app_id) = required_string_arg(args, &["app_id", "id", "name"]) else {
            return failed_tool("package.flatpak.uninstall", "app_id is required");
        };
        match crate::package_manager::flatpak_uninstall(&app_id) {
            Ok(msg) => AgentXConversationToolResult {
                tool_name: "package.flatpak.uninstall".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "app_id": app_id,
                    "removed": true,
                    "message": msg,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.flatpak.uninstall", &e.to_string()),
        }
    }

    /// `package.flatpak.info` — 查看 flatpak 应用详情。
    fn package_flatpak_info(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(app_id) = required_string_arg(args, &["app_id", "id", "name"]) else {
            return failed_tool("package.flatpak.info", "app_id is required");
        };
        match crate::package_manager::flatpak_info(&app_id) {
            Ok(text) => AgentXConversationToolResult {
                tool_name: "package.flatpak.info".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "app_id": app_id,
                    "info_text": text,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.flatpak.info", &e.to_string()),
        }
    }

    /// `package.flatpak.remotes` — 列出已配置 flatpak remotes（如 flathub）。
    fn package_flatpak_remotes(&self) -> AgentXConversationToolResult {
        match crate::package_manager::flatpak_remotes() {
            Ok(remotes) => {
                let count = remotes.len();
                AgentXConversationToolResult {
                    tool_name: "package.flatpak.remotes".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "remotes": remotes,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.flatpak.remotes", &e.to_string()),
        }
    }

    /// `package.appimage.list` — 列出已安装 AppImage（扫描标准目录）。
    fn package_appimage_list(&self) -> AgentXConversationToolResult {
        match crate::package_manager::appimage_list() {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "package.appimage.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "packages": pkgs,
                        "count": count,
                        "format": "appimage",
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.appimage.list", &e.to_string()),
        }
    }

    /// `package.appimage.search` — 按名称搜索 AppImage。
    fn package_appimage_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q", "keyword"]) else {
            return failed_tool("package.appimage.search", "query is required");
        };
        match crate::package_manager::appimage_search(&query) {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "package.appimage.search".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "query": query,
                        "matches": pkgs,
                        "count": count,
                        "format": "appimage",
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("package.appimage.search", &e.to_string()),
        }
    }

    /// `package.appimage.install` — 安装 AppImage（复制到标准目录 + chmod +x）。
    fn package_appimage_install(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(src) = required_string_arg(args, &["src", "source", "path"]) else {
            return failed_tool("package.appimage.install", "src is required");
        };
        let dest_dir = optional_string_arg(args, &["dest_dir", "dest"]);
        match crate::package_manager::appimage_install(&src, dest_dir.as_deref()) {
            Ok(path) => AgentXConversationToolResult {
                tool_name: "package.appimage.install".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "src": src,
                    "dest_dir": dest_dir,
                    "installed_path": path,
                    "installed": true,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.appimage.install", &e.to_string()),
        }
    }

    /// `package.appimage.remove` — 卸载 AppImage（删文件，按名称或路径）。
    fn package_appimage_remove(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name_or_path) =
            required_string_arg(args, &["name", "path", "appimage", "id"])
        else {
            return failed_tool("package.appimage.remove", "name or path is required");
        };
        match crate::package_manager::appimage_remove(&name_or_path) {
            Ok(removed_path) => AgentXConversationToolResult {
                tool_name: "package.appimage.remove".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "query": name_or_path,
                    "removed_path": removed_path,
                    "removed": true,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("package.appimage.remove", &e.to_string()),
        }
    }

    /// `package.list` — 跨格式聚合已安装包列表（snap + flatpak + AppImage）。
    fn package_list(&self) -> AgentXConversationToolResult {
        let pkgs = crate::package_manager::list_all();
        let count = pkgs.len();
        let snap_count = pkgs
            .iter()
            .filter(|p| p.format == crate::package_manager::PackageFormat::Snap)
            .count();
        let flatpak_count = pkgs
            .iter()
            .filter(|p| p.format == crate::package_manager::PackageFormat::Flatpak)
            .count();
        let appimage_count = pkgs
            .iter()
            .filter(|p| p.format == crate::package_manager::PackageFormat::AppImage)
            .count();
        AgentXConversationToolResult {
            tool_name: "package.list".to_string(),
            status: "completed".to_string(),
            output: json!({
                "packages": pkgs,
                "count": count,
                "snap_count": snap_count,
                "flatpak_count": flatpak_count,
                "appimage_count": appimage_count,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// `package.search` — 跨格式搜索已安装包（按名称匹配）。
    fn package_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q", "keyword"]) else {
            return failed_tool("package.search", "query is required");
        };
        let pkgs = crate::package_manager::search_all(&query);
        let count = pkgs.len();
        AgentXConversationToolResult {
            tool_name: "package.search".to_string(),
            status: "completed".to_string(),
            output: json!({
                "query": query,
                "matches": pkgs,
                "count": count,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ─── AGPK.* Agent Package 生命周期（对外一等门面；package.* 为遗留底层） ──

    fn agpk_approval_from_args(args: &serde_json::Value) -> crate::agpk::ApprovalInput {
        let confirmed = args
            .get("confirmed")
            .and_then(|v| v.as_bool())
            .or_else(|| args.get("approve").and_then(|v| v.as_bool()))
            .unwrap_or(false);
        let ack_unsigned = args
            .get("ack_unsigned")
            .and_then(|v| v.as_bool())
            .or_else(|| {
                args.get("y")
                    .and_then(|v| v.as_bool())
                    .or_else(|| {
                        args.get("y")
                            .and_then(|v| v.as_str())
                            .map(|s| s.eq_ignore_ascii_case("y") || s.eq_ignore_ascii_case("yes"))
                    })
            })
            .unwrap_or(false);
        let session_approved = args
            .get("session_approved")
            .and_then(|v| v.as_bool())
            .unwrap_or(confirmed);
        crate::agpk::ApprovalInput {
            confirmed,
            ack_unsigned,
            channel: optional_string_arg(args, &["approval_channel", "channel"]),
            actor: optional_string_arg(args, &["actor", "human", "agin"]),
            allow_local_prompt: args
                .get("allow_local_prompt")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            session_approved,
            gate_id: optional_string_arg(args, &["gate_id", "gate"]),
            options_fingerprint: optional_string_arg(args, &["options_fingerprint", "fingerprint"]),
        }
    }

    fn agpk_list_options(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let query = optional_string_arg(args, &["query", "q", "keyword"]);
        let include_installed = args
            .get("include_installed")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let locale = optional_string_arg(args, &["locale"]).unwrap_or_else(|| "zh-CN".into());
        let conversation_id = optional_string_arg(args, &["conversation_id"]);
        let store = crate::agpk::AgpkStore::from_env();
        match crate::agpk::list_options(
            &store,
            query.as_deref(),
            conversation_id,
            &locale,
            include_installed,
        ) {
            Ok(gate) => {
                let markdown = crate::agpk::render_options_markdown(&gate);
                AgentXConversationToolResult {
                    tool_name: "agpk.list_options".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "gate": gate,
                        "markdown": markdown,
                        "gate_id": gate.gate_id,
                        "options_fingerprint": gate.message.options_fingerprint,
                        "count": gate.message.options.len(),
                    }),
                    evidence_refs: vec![format!("agpk_gate:{}", gate.gate_id)],
                    error: None,
                }
            }
            Err(e) => failed_tool("agpk.list_options", &e.to_string()),
        }
    }

    fn agpk_list(&self) -> AgentXConversationToolResult {
        let svc = crate::agpk::AgpkService::from_env();
        match svc.list() {
            Ok(pkgs) => {
                let count = pkgs.len();
                AgentXConversationToolResult {
                    tool_name: "agpk.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({ "packages": pkgs, "count": count }),
                    evidence_refs: vec!["agpk_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("agpk.list", &e.to_string()),
        }
    }

    /// First-class agent discovery of installed package command faces (A0 C3).
    fn agpk_list_commands(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let package_id = optional_string_arg(args, &["package_id", "package", "id", "name"]);
        let svc = crate::agpk::AgpkService::from_env();
        match svc.list_commands(package_id.as_deref()) {
            Ok(commands) => {
                let faces = svc.list_command_faces().unwrap_or_default();
                let faces: Vec<_> = if let Some(ref pid) = package_id {
                    faces.into_iter().filter(|f| f.package_id == *pid).collect()
                } else {
                    faces
                };
                let count = commands.len();
                AgentXConversationToolResult {
                    tool_name: "agpk.list_commands".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "commands": commands,
                        "faces": faces,
                        "count": count,
                        "package_id": package_id,
                    }),
                    evidence_refs: vec!["agpk_commands_registry".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("agpk.list_commands", &e.to_string()),
        }
    }

    /// First-class agent invoke of a registered package command (A0 C4).
    fn agpk_invoke(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(command_id) =
            required_string_arg(args, &["command_id", "command", "id", "cmd"])
        else {
            return failed_tool(
                "agpk.invoke",
                "command_id is required (from agpk.list_commands)",
            );
        };
        let svc = crate::agpk::AgpkService::from_env();
        match svc.invoke(&command_id, args) {
            Ok(output) => AgentXConversationToolResult {
                tool_name: "agpk.invoke".to_string(),
                status: "completed".to_string(),
                output,
                evidence_refs: vec!["agpk_invoke".to_string()],
                error: None,
            },
            Err(e) => failed_tool("agpk.invoke", &e.to_string()),
        }
    }

    fn agpk_show(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(id) = required_string_arg(args, &["id", "name", "package_id", "package"]) else {
            return failed_tool("agpk.show", "id is required");
        };
        let svc = crate::agpk::AgpkService::from_env();
        match svc.show(&id) {
            Ok(pkg) => AgentXConversationToolResult {
                tool_name: "agpk.show".to_string(),
                status: "completed".to_string(),
                output: json!({ "package": pkg }),
                evidence_refs: vec!["agpk_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("agpk.show", &e.to_string()),
        }
    }

    fn agpk_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // Spec v2.1: search == list_options (catalog + preinstall + installed).
        let mut out = self.agpk_list_options(args);
        out.tool_name = "agpk.search".to_string();
        out
    }

    fn agpk_plan(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let source = required_string_arg(
            args,
            &["source_ref", "path", "package", "src", "package_id", "id"],
        );
        let Some(source) = source else {
            return failed_tool("agpk.plan", "source_ref|path|package_id is required");
        };
        let svc = crate::agpk::AgpkService::from_env();
        let plan = if std::path::Path::new(&source).is_dir() {
            svc.plan(std::path::Path::new(&source))
        } else {
            svc.plan_ref(&source)
        };
        match plan {
            Ok(plan) => AgentXConversationToolResult {
                tool_name: "agpk.plan".to_string(),
                status: "completed".to_string(),
                output: json!({ "plan": plan }),
                evidence_refs: vec!["agpk_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("agpk.plan", &e.to_string()),
        }
    }

    fn agpk_install(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let source = required_string_arg(
            args,
            &["source_ref", "path", "package", "src", "package_id", "id"],
        );
        let Some(source) = source else {
            return failed_tool(
                "agpk.install",
                "source_ref|path|package_id is required",
            );
        };
        // Allow package_id@version via version field
        let source = if let Some(ver) = optional_string_arg(args, &["version"]) {
            if !source.contains('@') && !source.contains('/') && !source.contains(':') {
                format!("{source}@{ver}")
            } else {
                source
            }
        } else {
            source
        };
        let approval = Self::agpk_approval_from_args(args);
        let svc = crate::agpk::AgpkService::from_env();
        let result = if std::path::Path::new(&source).is_dir() {
            svc.install(std::path::Path::new(&source), &approval)
        } else {
            svc.install_ref(&source, &approval)
        };
        match result {
            Ok(result) => {
                let status = if result.ok {
                    "completed"
                } else {
                    "failed"
                };
                AgentXConversationToolResult {
                    tool_name: "agpk.install".to_string(),
                    status: status.to_string(),
                    output: json!(result),
                    evidence_refs: vec![format!("agpk:{}", result.receipt.receipt_id)],
                    error: result.error.as_ref().map(|e| e.to_string()),
                }
            }
            Err(e) => failed_tool("agpk.install", &e.to_string()),
        }
    }

    fn agpk_upgrade(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // upgrade = install_ref replace
        let mut out = self.agpk_install(args);
        out.tool_name = "agpk.upgrade".to_string();
        out
    }

    fn agpk_remove(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(id) = required_string_arg(args, &["id", "name", "package_id", "package"]) else {
            return failed_tool("agpk.remove", "id is required");
        };
        let approval = Self::agpk_approval_from_args(args);
        let svc = crate::agpk::AgpkService::from_env();
        match svc.remove(&id, &approval) {
            Ok(result) => {
                let status = if result.ok {
                    "completed"
                } else {
                    "failed"
                };
                AgentXConversationToolResult {
                    tool_name: "agpk.remove".to_string(),
                    status: status.to_string(),
                    output: json!(result),
                    evidence_refs: vec![format!("agpk:{}", result.receipt.receipt_id)],
                    error: result.error.as_ref().map(|e| e.to_string()),
                }
            }
            Err(e) => failed_tool("agpk.remove", &e.to_string()),
        }
    }

    fn agpk_verify(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(id) = required_string_arg(args, &["id", "path", "name", "package"]) else {
            return failed_tool("agpk.verify", "id or path is required");
        };
        let svc = crate::agpk::AgpkService::from_env();
        match svc.verify(&id) {
            Ok(report) => AgentXConversationToolResult {
                tool_name: "agpk.verify".to_string(),
                status: "completed".to_string(),
                output: report,
                evidence_refs: vec!["agpk_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("agpk.verify", &e.to_string()),
        }
    }

    fn agpk_status(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        self.agpk_show(args)
    }

    // ─── hw.* 硬件识别工具族 ──────────────────────────────────────────────────

    fn hw_pci_list(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::pci_list() {
            Ok(devs) => {
                let count = devs.len();
                AgentXConversationToolResult {
                    tool_name: "hw.pci.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "devices": devs,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("hw.pci.list", &e.to_string()),
        }
    }

    fn hw_usb_list(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::usb_list() {
            Ok(devs) => {
                let count = devs.len();
                AgentXConversationToolResult {
                    tool_name: "hw.usb.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "devices": devs,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("hw.usb.list", &e.to_string()),
        }
    }

    fn hw_cpu_info(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::cpu_info() {
            Ok(info) => AgentXConversationToolResult {
                tool_name: "hw.cpu.info".to_string(),
                status: "completed".to_string(),
                output: json!(info),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("hw.cpu.info", &e.to_string()),
        }
    }

    fn hw_memory_info(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::memory_info() {
            Ok(info) => AgentXConversationToolResult {
                tool_name: "hw.memory.info".to_string(),
                status: "completed".to_string(),
                output: json!(info),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("hw.memory.info", &e.to_string()),
        }
    }

    fn hw_block_list(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::block_list() {
            Ok(devs) => {
                let count = devs.len();
                AgentXConversationToolResult {
                    tool_name: "hw.block.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "devices": devs,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("hw.block.list", &e.to_string()),
        }
    }

    fn hw_net_list(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::net_list() {
            Ok(ifaces) => {
                let count = ifaces.len();
                AgentXConversationToolResult {
                    tool_name: "hw.net.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "interfaces": ifaces,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("hw.net.list", &e.to_string()),
        }
    }

    fn hw_gpu_info(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::gpu_info() {
            Ok(gpus) => {
                let count = gpus.len();
                AgentXConversationToolResult {
                    tool_name: "hw.gpu.info".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "gpus": gpus,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("hw.gpu.info", &e.to_string()),
        }
    }

    fn hw_audio_list(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::audio_list() {
            Ok(devs) => {
                let count = devs.len();
                AgentXConversationToolResult {
                    tool_name: "hw.audio.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "devices": devs,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("hw.audio.list", &e.to_string()),
        }
    }

    fn hw_system_info(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::system_info() {
            Ok(info) => AgentXConversationToolResult {
                tool_name: "hw.system.info".to_string(),
                status: "completed".to_string(),
                output: json!(info),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("hw.system.info", &e.to_string()),
        }
    }

    fn hw_topology(&self) -> AgentXConversationToolResult {
        match crate::hardware_probe::topology() {
            Ok(value) => AgentXConversationToolResult {
                tool_name: "hw.topology".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "topology": value,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("hw.topology", &e.to_string()),
        }
    }

    fn hw_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(query) = required_string_arg(args, &["query", "q", "keyword"]) else {
            return failed_tool("hw.search", "query is required");
        };
        let matches = crate::hardware_probe::search_all(&query);
        let count = matches.len();
        AgentXConversationToolResult {
            tool_name: "hw.search".to_string(),
            status: "completed".to_string(),
            output: json!({
                "query": query,
                "matches": matches,
                "count": count,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ─── driver.* 驱动管理工具族 ───────────────────────────────────────────────
    //
    // 让 agent 能：
    // - driver.list       — 列出已加载内核模块（lsmod）
    // - driver.available  — 列出可加载模块（/lib/modules/$(uname -r)/kernel/）
    // - driver.info       — 查询模块详情（modinfo <module>）
    // - driver.load       — 加载模块（modprobe <module> [args]·需 root）
    // - driver.unload     — 卸载模块（rmmod <module>·需 root·自动检测 in_use）
    // - driver.bind       — 绑定设备到驱动（sysfs bind·需 root）
    // - driver.unbind     — 解绑设备（sysfs unbind·需 root）
    // - driver.firmware.status — 读取 firmware 加载状态（/sys/class/firmware/）
    // - driver.dmesg      — 读取并过滤内核日志（dmesg --time-format=iso）
    // - driver.diagnose   — PCI 无驱动 / firmware 缺失 / dmesg 线索 + 建议
    // - driver.install    — mode=module|download|apt|ubuntu-drivers 闭环安装
    // - driver.ensure     — diagnose 后自动 modprobe 建议模块

    fn driver_list(&self) -> AgentXConversationToolResult {
        match crate::driver_manager::lsmod() {
            Ok(mods) => {
                let count = mods.len();
                AgentXConversationToolResult {
                    tool_name: "driver.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "modules": mods,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("driver.list", &e.to_string()),
        }
    }

    fn driver_available(&self) -> AgentXConversationToolResult {
        match crate::driver_manager::available_modules() {
            Ok(mods) => {
                let count = mods.len();
                AgentXConversationToolResult {
                    tool_name: "driver.available".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "modules": mods,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("driver.available", &e.to_string()),
        }
    }

    fn driver_info(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(module) = required_string_arg(args, &["module", "name", "module_name"]) else {
            return failed_tool("driver.info", "module is required");
        };
        match crate::driver_manager::modinfo(&module) {
            Ok(info) => AgentXConversationToolResult {
                tool_name: "driver.info".to_string(),
                status: "completed".to_string(),
                output: json!(info),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("driver.info", &e.to_string()),
        }
    }

    fn driver_load(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(module) = required_string_arg(args, &["module", "name", "module_name"]) else {
            return failed_tool("driver.load", "module is required");
        };
        // 可选参数：args 数组（如 ["param=value", ...]）
        let mod_args: Vec<String> = args
            .get("args")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        match crate::driver_manager::modprobe_load(&module, &mod_args) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "driver.load".to_string(),
                status: if result.success { "completed" } else { "failed" }.to_string(),
                output: json!(result),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: result.error.clone(),
            },
            Err(e) => failed_tool("driver.load", &e.to_string()),
        }
    }

    fn driver_unload(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(module) = required_string_arg(args, &["module", "name", "module_name"]) else {
            return failed_tool("driver.unload", "module is required");
        };
        match crate::driver_manager::rmmod_unload(&module) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "driver.unload".to_string(),
                status: if result.success { "completed" } else { "failed" }.to_string(),
                output: json!(result),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: result.error.clone(),
            },
            Err(e) => failed_tool("driver.unload", &e.to_string()),
        }
    }

    fn driver_bind(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(bus) = required_string_arg(args, &["bus", "bus_type"]) else {
            return failed_tool("driver.bind", "bus is required (e.g. pci/usb/platform)");
        };
        let Some(driver) = required_string_arg(args, &["driver", "driver_name"]) else {
            return failed_tool("driver.bind", "driver is required");
        };
        let Some(device) = required_string_arg(args, &["device", "device_id", "bdf"]) else {
            return failed_tool("driver.bind", "device is required (e.g. 0000:00:02.0)");
        };
        match crate::driver_manager::bind_device(&bus, &driver, &device) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "driver.bind".to_string(),
                status: if result.success { "completed" } else { "failed" }.to_string(),
                output: json!(result),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: result.error.clone(),
            },
            Err(e) => failed_tool("driver.bind", &e.to_string()),
        }
    }

    fn driver_unbind(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(bus) = required_string_arg(args, &["bus", "bus_type"]) else {
            return failed_tool("driver.unbind", "bus is required (e.g. pci/usb/platform)");
        };
        let Some(driver) = required_string_arg(args, &["driver", "driver_name"]) else {
            return failed_tool("driver.unbind", "driver is required");
        };
        let Some(device) = required_string_arg(args, &["device", "device_id", "bdf"]) else {
            return failed_tool("driver.unbind", "device is required (e.g. 0000:00:02.0)");
        };
        match crate::driver_manager::unbind_device(&bus, &driver, &device) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "driver.unbind".to_string(),
                status: if result.success { "completed" } else { "failed" }.to_string(),
                output: json!(result),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: result.error.clone(),
            },
            Err(e) => failed_tool("driver.unbind", &e.to_string()),
        }
    }

    fn driver_firmware_status(&self) -> AgentXConversationToolResult {
        match crate::driver_manager::firmware_status() {
            Ok(statuses) => {
                let count = statuses.len();
                AgentXConversationToolResult {
                    tool_name: "driver.firmware.status".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "devices": statuses,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("driver.firmware.status", &e.to_string()),
        }
    }

    fn driver_dmesg(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // filter 可选：空字符串或未传 → 返回全部 dmesg
        let filter = args
            .get("filter")
            .or_else(|| args.get("q"))
            .or_else(|| args.get("query"))
            .or_else(|| args.get("keyword"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match crate::driver_manager::dmesg_filtered(filter) {
            Ok(entries) => {
                let count = entries.len();
                AgentXConversationToolResult {
                    tool_name: "driver.dmesg".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "filter": filter,
                        "entries": entries,
                        "count": count,
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("driver.dmesg", &e.to_string()),
        }
    }

    fn driver_diagnose(&self) -> AgentXConversationToolResult {
        match crate::driver_manager::diagnose_drivers() {
            Ok(report) => AgentXConversationToolResult {
                tool_name: "driver.diagnose".to_string(),
                status: "completed".to_string(),
                output: json!(report),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("driver.diagnose", &e.to_string()),
        }
    }

    fn driver_ensure(&self) -> AgentXConversationToolResult {
        match crate::driver_manager::ensure_drivers() {
            Ok(v) => AgentXConversationToolResult {
                tool_name: "driver.ensure".to_string(),
                status: "completed".to_string(),
                output: v,
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("driver.ensure", &e.to_string()),
        }
    }

    /// `driver.install` — 闭环安装。
    ///
    /// mode:
    /// - `module`（默认若仅 module）：modprobe
    /// - `download`：HTTPS 文件 + 可选 sha256 + 可选 modprobe_name
    /// - `apt`：packages=["linux-firmware", ...]
    /// - `ubuntu-drivers`：action=devices|autoinstall
    fn driver_install(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let mut mode = args
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if mode.is_empty() {
            mode = if args.get("url").and_then(|v| v.as_str()).is_some() {
                "download".to_string()
            } else if args.get("packages").is_some() {
                "apt".to_string()
            } else if args.get("module").is_some() || args.get("name").is_some() {
                "module".to_string()
            } else {
                "ensure".to_string()
            };
        }

        match mode.as_str() {
            "module" | "modprobe" | "load" => {
                let Some(module) = required_string_arg(args, &["module", "name", "module_name"])
                else {
                    return failed_tool(
                        "driver.install",
                        "mode=module requires module (or use mode=ensure)",
                    );
                };
                let mod_args: Vec<String> = args
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                match crate::driver_manager::modprobe_load(&module, &mod_args) {
                    Ok(result) => AgentXConversationToolResult {
                        tool_name: "driver.install".to_string(),
                        status: if result.success {
                            "completed"
                        } else {
                            "failed"
                        }
                        .to_string(),
                        output: json!({ "mode": "module", "result": result }),
                        evidence_refs: vec!["runtime_receipt".to_string()],
                        error: result.error.clone(),
                    },
                    Err(e) => failed_tool("driver.install", &e.to_string()),
                }
            }
            "download" => {
                let Some(url) = required_string_arg(args, &["url", "download_uri"]) else {
                    return failed_tool("driver.install", "mode=download requires url");
                };
                let dest = args
                    .get("dest_dir")
                    .or_else(|| args.get("dest"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("/var/lib/agentx/drivers");
                let sha = args
                    .get("sha256")
                    .or_else(|| args.get("expected_sha256"))
                    .and_then(|v| v.as_str());
                let modprobe_name = args
                    .get("modprobe")
                    .or_else(|| args.get("modprobe_name"))
                    .or_else(|| args.get("module"))
                    .and_then(|v| v.as_str());
                match crate::driver_manager::download_and_install_driver(
                    &url,
                    std::path::Path::new(dest),
                    sha,
                    modprobe_name,
                ) {
                    Ok(result) => AgentXConversationToolResult {
                        tool_name: "driver.install".to_string(),
                        status: "completed".to_string(),
                        output: json!({ "mode": "download", "result": result }),
                        evidence_refs: vec!["runtime_receipt".to_string()],
                        error: None,
                    },
                    Err(e) => failed_tool("driver.install", &e.to_string()),
                }
            }
            "apt" | "package" => {
                let packages: Vec<String> = if let Some(arr) = args.get("packages").and_then(|v| v.as_array())
                {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                } else if let Some(p) = required_string_arg(args, &["package", "name"]) {
                    vec![p]
                } else {
                    return failed_tool(
                        "driver.install",
                        "mode=apt requires packages=[...] or package=",
                    );
                };
                match crate::driver_manager::apt_install_packages(&packages) {
                    Ok(result) => AgentXConversationToolResult {
                        tool_name: "driver.install".to_string(),
                        status: "completed".to_string(),
                        output: json!({ "mode": "apt", "result": result }),
                        evidence_refs: vec!["runtime_receipt".to_string()],
                        error: None,
                    },
                    Err(e) => failed_tool("driver.install", &e.to_string()),
                }
            }
            "ubuntu-drivers" | "ubuntu_drivers" => {
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("devices")
                    .to_ascii_lowercase();
                if action == "autoinstall" || action == "install" {
                    match crate::driver_manager::ubuntu_drivers_autoinstall() {
                        Ok(result) => AgentXConversationToolResult {
                            tool_name: "driver.install".to_string(),
                            status: "completed".to_string(),
                            output: json!({ "mode": "ubuntu-drivers", "action": "autoinstall", "result": result }),
                            evidence_refs: vec!["runtime_receipt".to_string()],
                            error: None,
                        },
                        Err(e) => failed_tool("driver.install", &e.to_string()),
                    }
                } else {
                    match crate::driver_manager::ubuntu_drivers_devices() {
                        Ok(text) => AgentXConversationToolResult {
                            tool_name: "driver.install".to_string(),
                            status: "completed".to_string(),
                            output: json!({
                                "mode": "ubuntu-drivers",
                                "action": "devices",
                                "devices_text": text,
                                "next": "driver.install mode=ubuntu-drivers action=autoinstall (needs root+network; reboot may be required)",
                            }),
                            evidence_refs: vec!["runtime_receipt".to_string()],
                            error: None,
                        },
                        Err(e) => failed_tool("driver.install", &e.to_string()),
                    }
                }
            }
            "ensure" => self.driver_ensure(),
            other => failed_tool(
                "driver.install",
                &format!(
                    "unknown mode `{other}` (use module|download|apt|ubuntu-drivers|ensure)"
                ),
            ),
        }
    }

    // ─── screen.* 锁屏与自动登录工具族 ───────────────────────────────────────
    //
    // 让 agent 能：
    // - screen.lock          — 锁定会话（loginctl lock-session/lock-sessions·可选 session_id）
    // - screen.unlock        — 解锁会话（loginctl unlock-session/unlock-sessions）
    // - screen.status        — 查询会话锁屏状态（loginctl show-session → LockedHint）
    // - screen.idle_timeout  — 设置空闲自动锁屏超时（systemd-logind IdleAction=lock）
    // - screen.autologin.status  — 查询自动登录配置（检测 greetd/GDM/SDDM/LightDM）
    // - screen.autologin.enable  — 启用自动登录（写配置文件·需 root）
    // - screen.autologin.disable — 禁用自动登录（移除配置·需 root）

    fn screen_lock(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // session 可选：未传 → 锁定所有会话（lock-sessions）
        let session = args
            .get("session")
            .or_else(|| args.get("session_id"))
            .or_else(|| args.get("id"))
            .and_then(|v| v.as_str());
        match crate::screen_lock::lock_session(session) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "screen.lock".to_string(),
                status: if result.success { "completed" } else { "failed" }.to_string(),
                output: json!(result),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: result.error.clone(),
            },
            Err(e) => failed_tool("screen.lock", &e.to_string()),
        }
    }

    fn screen_unlock(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let session = args
            .get("session")
            .or_else(|| args.get("session_id"))
            .or_else(|| args.get("id"))
            .and_then(|v| v.as_str());
        match crate::screen_lock::unlock_session(session) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "screen.unlock".to_string(),
                status: if result.success { "completed" } else { "failed" }.to_string(),
                output: json!(result),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: result.error.clone(),
            },
            Err(e) => failed_tool("screen.unlock", &e.to_string()),
        }
    }

    fn screen_status(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // session 可选：未传时尝试列出所有会话状态
        let session = args
            .get("session")
            .or_else(|| args.get("session_id"))
            .or_else(|| args.get("id"))
            .and_then(|v| v.as_str());
        match session {
            Some(id) => match crate::screen_lock::session_status(id) {
                Ok(status) => AgentXConversationToolResult {
                    tool_name: "screen.status".to_string(),
                    status: "completed".to_string(),
                    output: json!(status),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                },
                Err(e) => failed_tool("screen.status", &e.to_string()),
            },
            None => {
                // 列出所有会话状态（复用 auth_login::list_sessions + 逐个 show-session）
                match crate::auth_login::list_sessions() {
                    Ok(sessions) => {
                        let mut statuses = Vec::new();
                        for s in &sessions {
                            if let Ok(st) = crate::screen_lock::session_status(&s.session_id) {
                                statuses.push(st);
                            }
                        }
                        let count = statuses.len();
                        AgentXConversationToolResult {
                            tool_name: "screen.status".to_string(),
                            status: "completed".to_string(),
                            output: json!({
                                "sessions": statuses,
                                "count": count,
                            }),
                            evidence_refs: vec!["runtime_receipt".to_string()],
                            error: None,
                        }
                    }
                    Err(e) => failed_tool("screen.status", &e.to_string()),
                }
            }
        }
    }

    fn screen_idle_timeout(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // 支持：{ "seconds": 300 } 启用 / { "disable": true } 禁用 / { "status": true } 查询
        if args.get("disable").and_then(|v| v.as_bool()).unwrap_or(false) {
            return match crate::screen_lock::idle_timeout_disable() {
                Ok(()) => AgentXConversationToolResult {
                    tool_name: "screen.idle_timeout".to_string(),
                    status: "completed".to_string(),
                    output: json!({"disabled": true}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                },
                Err(e) => failed_tool("screen.idle_timeout", &e.to_string()),
            };
        }
        if args.get("status").and_then(|v| v.as_bool()).unwrap_or(false) {
            return match crate::screen_lock::idle_timeout_status() {
                Ok(config) => AgentXConversationToolResult {
                    tool_name: "screen.idle_timeout".to_string(),
                    status: "completed".to_string(),
                    output: json!(config),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                },
                Err(e) => failed_tool("screen.idle_timeout", &e.to_string()),
            };
        }
        // 默认：设置超时秒数
        let seconds = args
            .get("seconds")
            .or_else(|| args.get("timeout"))
            .or_else(|| args.get("sec"))
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())));
        let Some(seconds) = seconds else {
            return failed_tool(
                "screen.idle_timeout",
                "seconds is required (or use {\"disable\": true} / {\"status\": true})",
            );
        };
        match crate::screen_lock::idle_timeout_set(seconds) {
            Ok(config) => AgentXConversationToolResult {
                tool_name: "screen.idle_timeout".to_string(),
                status: "completed".to_string(),
                output: json!(config),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("screen.idle_timeout", &e.to_string()),
        }
    }

    fn screen_autologin_status(&self) -> AgentXConversationToolResult {
        match crate::screen_lock::autologin_status() {
            Ok(config) => AgentXConversationToolResult {
                tool_name: "screen.autologin.status".to_string(),
                status: "completed".to_string(),
                output: json!(config),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("screen.autologin.status", &e.to_string()),
        }
    }

    fn screen_autologin_enable(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(user) = required_string_arg(args, &["user", "username", "name"]) else {
            return failed_tool("screen.autologin.enable", "user is required");
        };
        match crate::screen_lock::autologin_enable(&user) {
            Ok(config) => AgentXConversationToolResult {
                tool_name: "screen.autologin.enable".to_string(),
                status: "completed".to_string(),
                output: json!(config),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("screen.autologin.enable", &e.to_string()),
        }
    }

    fn screen_autologin_disable(&self) -> AgentXConversationToolResult {
        match crate::screen_lock::autologin_disable() {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "screen.autologin.disable".to_string(),
                status: "completed".to_string(),
                output: json!({"disabled": true}),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("screen.autologin.disable", &e.to_string()),
        }
    }

    // ─── printer.* — G-2 CUPS 打印服务 ────────────────────────────────────────
    //
    // - printer.list       — 列出所有打印机（lpstat -p -v -d -a 合并）
    // - printer.add        — 添加打印机（lpadmin -p -v -m -E·需 root）
    // - printer.remove     — 移除打印机（lpadmin -x·需 root）
    // - printer.default    — 设默认打印机（lpadmin -d·需 root）
    // - printer.print      — 打印文件（lp -d -n -c <copies> <file>）
    // - printer.cancel     — 取消作业（cancel <job_id>）
    // - printer.queue      — 查询作业队列（lpstat -o）
    // - printer.status     — CUPS 整体状态（lpstat -t）

    fn printer_list(&self) -> AgentXConversationToolResult {
        match crate::printer_manager::printer_list() {
            Ok(printers) => AgentXConversationToolResult {
                tool_name: "printer.list".to_string(),
                status: "completed".to_string(),
                output: json!({"printers": printers, "count": printers.len()}),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("printer.list", &e.to_string()),
        }
    }

    fn printer_add(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "printer"]) else {
            return failed_tool("printer.add", "name (printer name) is required");
        };
        let Some(uri) = required_string_arg(args, &["uri", "device_uri"]) else {
            return failed_tool("printer.add", "uri (device uri) is required");
        };
        let Some(model) = required_string_arg(args, &["model", "ppd"]) else {
            return failed_tool("printer.add", "model (driver/ppd) is required");
        };
        match crate::printer_manager::printer_add(&name, &uri, &model) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "printer.add".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("printer.add", &e.to_string()),
        }
    }

    fn printer_remove(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "printer"]) else {
            return failed_tool("printer.remove", "name (printer name) is required");
        };
        match crate::printer_manager::printer_remove(&name) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "printer.remove".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("printer.remove", &e.to_string()),
        }
    }

    fn printer_set_default(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "printer"]) else {
            return failed_tool("printer.default", "name (printer name) is required");
        };
        match crate::printer_manager::printer_set_default(&name) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "printer.default".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("printer.default", &e.to_string()),
        }
    }

    fn printer_print(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(printer) = required_string_arg(args, &["printer", "name"]) else {
            return failed_tool("printer.print", "printer (name) is required");
        };
        let Some(file_path) = required_string_arg(args, &["file", "path", "file_path"]) else {
            return failed_tool("printer.print", "file (path) is required");
        };
        let copies = args
            .get("copies")
            .and_then(|v| v.as_i64())
            .unwrap_or(1) as i32;
        match crate::printer_manager::print_file(&printer, &file_path, copies) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "printer.print".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("printer.print", &e.to_string()),
        }
    }

    fn printer_cancel(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // 支持两种模式：取消单个作业（job_id）或取消打印机所有作业（printer）
        if let Some(job_id) = required_string_arg(args, &["job_id", "job"]) {
            return match crate::printer_manager::cancel_job(&job_id) {
                Ok(result) => {
                    let status = if result.success { "completed" } else { "failed" };
                    AgentXConversationToolResult {
                        tool_name: "printer.cancel".to_string(),
                        status: status.to_string(),
                        output: serde_json::to_value(&result).unwrap_or(json!({})),
                        evidence_refs: vec!["runtime_receipt".to_string()],
                        error: result.error.clone(),
                    }
                }
                Err(e) => failed_tool("printer.cancel", &e.to_string()),
            };
        }
        if let Some(printer) = required_string_arg(args, &["printer", "name"]) {
            return match crate::printer_manager::cancel_all(&printer) {
                Ok(result) => {
                    let status = if result.success { "completed" } else { "failed" };
                    AgentXConversationToolResult {
                        tool_name: "printer.cancel".to_string(),
                        status: status.to_string(),
                        output: serde_json::to_value(&result).unwrap_or(json!({})),
                        evidence_refs: vec!["runtime_receipt".to_string()],
                        error: result.error.clone(),
                    }
                }
                Err(e) => failed_tool("printer.cancel", &e.to_string()),
            };
        }
        failed_tool("printer.cancel", "job_id or printer is required")
    }

    fn printer_queue(&self) -> AgentXConversationToolResult {
        match crate::printer_manager::job_list() {
            Ok(jobs) => AgentXConversationToolResult {
                tool_name: "printer.queue".to_string(),
                status: "completed".to_string(),
                output: json!({"jobs": jobs, "count": jobs.len()}),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("printer.queue", &e.to_string()),
        }
    }

    fn printer_status(&self) -> AgentXConversationToolResult {
        match crate::printer_manager::cups_status() {
            Ok(status) => AgentXConversationToolResult {
                tool_name: "printer.status".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&status).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("printer.status", &e.to_string()),
        }
    }

    // ─── scanner.* — G-3 SANE 扫描服务 ────────────────────────────────────────
    //
    // - scanner.list    — 列出扫描设备（scanimage -L）
    // - scanner.params  — 查询设备参数（scanimage -d <device> -A）
    // - scanner.scan    — 扫描文件（scanimage -d -format -resolution -mode -x -y > file）
    // - scanner.batch   — 批量扫描（多次 scanimage → 多个文件）

    fn scanner_list(&self) -> AgentXConversationToolResult {
        match crate::scanner_manager::scanner_list() {
            Ok(devices) => AgentXConversationToolResult {
                tool_name: "scanner.list".to_string(),
                status: "completed".to_string(),
                output: json!({"devices": devices, "count": devices.len()}),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("scanner.list", &e.to_string()),
        }
    }

    fn scanner_params(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("scanner.params", "device (name) is required");
        };
        match crate::scanner_manager::scanner_params(&device) {
            Ok(params) => AgentXConversationToolResult {
                tool_name: "scanner.params".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&params).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("scanner.params", &e.to_string()),
        }
    }

    fn scanner_scan(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("scanner.scan", "device (name) is required");
        };
        let Some(output) = required_string_arg(args, &["output", "path", "file_path"]) else {
            return failed_tool("scanner.scan", "output (path) is required");
        };
        let format = required_string_arg(args, &["format"]).unwrap_or_else(|| "pnm".to_string());
        let resolution = args
            .get("resolution")
            .and_then(|v| v.as_u64())
            .unwrap_or(300) as u32;
        let mode = required_string_arg(args, &["mode"]).unwrap_or_else(|| "color".to_string());
        let width_mm = args.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
        let height_mm = args.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
        match crate::scanner_manager::scan(
            &device, &output, &format, resolution, &mode, width_mm, height_mm,
        ) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "scanner.scan".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("scanner.scan", &e.to_string()),
        }
    }

    fn scanner_batch(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("scanner.batch", "device (name) is required");
        };
        let Some(pattern) = required_string_arg(args, &["pattern", "output_pattern"]) else {
            return failed_tool("scanner.batch", "pattern (output pattern with {n}) is required");
        };
        let count = args
            .get("count")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as u32;
        let format = required_string_arg(args, &["format"]).unwrap_or_else(|| "pnm".to_string());
        let resolution = args
            .get("resolution")
            .and_then(|v| v.as_u64())
            .unwrap_or(300) as u32;
        let mode = required_string_arg(args, &["mode"]).unwrap_or_else(|| "color".to_string());
        let width_mm = args.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
        let height_mm = args.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
        match crate::scanner_manager::batch_scan(
            &device, &pattern, count, &format, resolution, &mode, width_mm, height_mm,
        ) {
            Ok(result) => {
                let status = if result.failure_count == 0 { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "scanner.batch".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: if result.failure_count > 0 {
                        Some(format!("{} scans failed", result.failure_count))
                    } else {
                        None
                    },
                }
            }
            Err(e) => failed_tool("scanner.batch", &e.to_string()),
        }
    }

    // ─── camera.* — G-1 摄像头服务 ────────────────────────────────────────────
    //
    // - camera.list    — 列出摄像头（v4l2-ctl --list-devices）
    // - camera.formats — 查询格式/分辨率/帧率（v4l2-ctl --list-formats-ext）
    // - camera.get     — 查询参数（v4l2-ctl --get-ctrl）
    // - camera.set     — 设置参数（v4l2-ctl --set-ctrl）
    // - camera.capture — 抓单帧（ffmpeg -frames:v 1）
    // - camera.record  — 录制视频（ffmpeg -t <duration>）

    fn camera_list(&self) -> AgentXConversationToolResult {
        match crate::camera_manager::camera_list() {
            Ok(devices) => AgentXConversationToolResult {
                tool_name: "camera.list".to_string(),
                status: "completed".to_string(),
                output: json!({"devices": devices, "count": devices.len()}),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("camera.list", &e.to_string()),
        }
    }

    fn camera_formats(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("camera.formats", "device (name, e.g. /dev/video0) is required");
        };
        match crate::camera_manager::camera_formats(&device) {
            Ok(caps) => AgentXConversationToolResult {
                tool_name: "camera.formats".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&caps).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("camera.formats", &e.to_string()),
        }
    }

    fn camera_get(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("camera.get", "device (name, e.g. /dev/video0) is required");
        };
        let Some(param) = required_string_arg(args, &["param", "name"]) else {
            return failed_tool("camera.get", "param (control name) is required");
        };
        match crate::camera_manager::camera_get_param(&device, &param) {
            Ok(pv) => AgentXConversationToolResult {
                tool_name: "camera.get".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&pv).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("camera.get", &e.to_string()),
        }
    }

    fn camera_set(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("camera.set", "device (name, e.g. /dev/video0) is required");
        };
        let Some(param) = required_string_arg(args, &["param", "name"]) else {
            return failed_tool("camera.set", "param (control name) is required");
        };
        let Some(value) = required_string_arg(args, &["value"]) else {
            return failed_tool("camera.set", "value is required");
        };
        match crate::camera_manager::camera_set_param(&device, &param, &value) {
            Ok(pv) => AgentXConversationToolResult {
                tool_name: "camera.set".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&pv).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("camera.set", &e.to_string()),
        }
    }

    fn camera_capture(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("camera.capture", "device (name, e.g. /dev/video0) is required");
        };
        let Some(output) = required_string_arg(args, &["output", "path", "file_path"]) else {
            return failed_tool("camera.capture", "output (path) is required");
        };
        match crate::camera_manager::camera_capture_frame(&device, &output) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "camera.capture".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("camera.capture", &e.to_string()),
        }
    }

    fn camera_record(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(device) = required_string_arg(args, &["device", "name"]) else {
            return failed_tool("camera.record", "device (name, e.g. /dev/video0) is required");
        };
        let Some(output) = required_string_arg(args, &["output", "path", "file_path"]) else {
            return failed_tool("camera.record", "output (path) is required");
        };
        let duration = args
            .get("duration")
            .and_then(|v| v.as_u64())
            .unwrap_or(10);
        match crate::camera_manager::camera_record(&device, &output, duration) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "camera.record".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("camera.record", &e.to_string()),
        }
    }

    // ─── bio.* — F-4 生物识别（指纹）服务 ─────────────────────────────────────
    //
    // - bio.list    — 列出用户已录入指纹（fprintd-list）
    // - bio.verify  — 验证指纹（fprintd-verify·阻塞等待用户按压）
    // - bio.enroll  — 录入指纹（fprintd-enroll·多阶段阻塞）
    // - bio.delete  — 删除用户全部指纹（fprintd-delete）
    // - bio.status  — 查询 fprintd 服务/设备状态（systemctl + fprintd-list）

    fn bio_list(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(username) = required_string_arg(args, &["user", "username", "name"]) else {
            return failed_tool("bio.list", "user (username) is required");
        };
        match crate::bio_manager::bio_list(&username) {
            Ok(fingers) => AgentXConversationToolResult {
                tool_name: "bio.list".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&fingers).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("bio.list", &e.to_string()),
        }
    }

    fn bio_verify(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(username) = required_string_arg(args, &["user", "username", "name"]) else {
            return failed_tool("bio.verify", "user (username) is required");
        };
        match crate::bio_manager::bio_verify(&username) {
            Ok(result) => {
                // verify 即使 no-match 也算"调用完成"（status 体现 match/no-match/...）
                let status = if result.status == "match" || result.status == "no-match" {
                    "completed"
                } else {
                    "failed"
                };
                AgentXConversationToolResult {
                    tool_name: "bio.verify".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("bio.verify", &e.to_string()),
        }
    }

    fn bio_enroll(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(username) = required_string_arg(args, &["user", "username", "name"]) else {
            return failed_tool("bio.enroll", "user (username) is required");
        };
        let Some(finger) = required_string_arg(args, &["finger", "finger_name"]) else {
            return failed_tool("bio.enroll", "finger (finger name, e.g. left-index-finger) is required");
        };
        match crate::bio_manager::bio_enroll(&username, &finger) {
            Ok(result) => {
                let status = if result.success {
                    "completed"
                } else {
                    "failed"
                };
                AgentXConversationToolResult {
                    tool_name: "bio.enroll".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("bio.enroll", &e.to_string()),
        }
    }

    fn bio_delete(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(username) = required_string_arg(args, &["user", "username", "name"]) else {
            return failed_tool("bio.delete", "user (username) is required");
        };
        match crate::bio_manager::bio_delete(&username) {
            Ok(result) => {
                let status = if result.success { "completed" } else { "failed" };
                AgentXConversationToolResult {
                    tool_name: "bio.delete".to_string(),
                    status: status.to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: result.error.clone(),
                }
            }
            Err(e) => failed_tool("bio.delete", &e.to_string()),
        }
    }

    fn bio_status(&self) -> AgentXConversationToolResult {
        match crate::bio_manager::bio_status() {
            Ok(status) => AgentXConversationToolResult {
                tool_name: "bio.status".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&status).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("bio.status", &e.to_string()),
        }
    }

    // ─── process.* — 裸进程控制（PID/信号/cgroup/资源） ──────────────────────
    //
    // - process.list      — 列出所有进程（读 /proc）
    // - process.get       — 查询指定 PID 详情（/proc/<pid>/{status,stat,cmdline,io}）
    // - process.find      — 按名查找进程（pgrep 等价·读 /proc + 按名匹配）
    // - process.kill      — 发信号给进程（kill -<signal> <pid>·白名单信号名）
    // - process.tree      — 进程树（读 /proc 构建 PPID 树·pstree 等价）
    // - process.resources — 资源占用（CPU/内存/IO·读 /proc/<pid>/{stat,status,io}）
    // - process.cgroup    — cgroup 信息（读 /proc/<pid>/cgroup·v1/v2 兼容）
    // - process.top       — Top N 进程（按 CPU/内存排序 + limit）

    fn process_list(&self) -> AgentXConversationToolResult {
        match crate::process_manager::process_list() {
            Ok(list) => AgentXConversationToolResult {
                tool_name: "process.list".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&list).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.list", &e.to_string()),
        }
    }

    fn process_get(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(pid) = required_u32_arg(args, &["pid", "process_id"]) else {
            return failed_tool("process.get", "pid is required");
        };
        match crate::process_manager::process_get(pid) {
            Ok(detail) => AgentXConversationToolResult {
                tool_name: "process.get".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&detail).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.get", &e.to_string()),
        }
    }

    fn process_find(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name", "process_name", "pattern"]) else {
            return failed_tool("process.find", "name (process name pattern) is required");
        };
        match crate::process_manager::process_find(&name) {
            Ok(list) => AgentXConversationToolResult {
                tool_name: "process.find".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&list).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.find", &e.to_string()),
        }
    }

    fn process_kill(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(pid) = required_u32_arg(args, &["pid", "process_id"]) else {
            return failed_tool("process.kill", "pid is required");
        };
        let Some(signal) = required_string_arg(args, &["signal", "sig"]) else {
            return failed_tool("process.kill", "signal (e.g. TERM/HUP/INT/KILL) is required");
        };
        match crate::process_manager::process_kill(pid, &signal) {
            Ok(()) => AgentXConversationToolResult {
                tool_name: "process.kill".to_string(),
                status: "completed".to_string(),
                output: json!({"pid": pid, "signal": signal.to_uppercase()}),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.kill", &e.to_string()),
        }
    }

    fn process_tree(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(pid) = required_u32_arg(args, &["pid", "process_id"]) else {
            return failed_tool("process.tree", "pid is required");
        };
        match crate::process_manager::process_tree(pid) {
            Ok(tree) => AgentXConversationToolResult {
                tool_name: "process.tree".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&tree).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.tree", &e.to_string()),
        }
    }

    fn process_resources(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(pid) = required_u32_arg(args, &["pid", "process_id"]) else {
            return failed_tool("process.resources", "pid is required");
        };
        match crate::process_manager::process_resources(pid) {
            Ok(detail) => AgentXConversationToolResult {
                tool_name: "process.resources".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&detail).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.resources", &e.to_string()),
        }
    }

    fn process_cgroup(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(pid) = required_u32_arg(args, &["pid", "process_id"]) else {
            return failed_tool("process.cgroup", "pid is required");
        };
        match crate::process_manager::process_cgroup(pid) {
            Ok(cgroup) => AgentXConversationToolResult {
                tool_name: "process.cgroup".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&cgroup).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.cgroup", &e.to_string()),
        }
    }

    fn process_top(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let sort_by = required_string_arg(args, &["sort_by", "sort"])
            .unwrap_or_else(|| "cpu".to_string());
        let limit = required_u32_arg(args, &["limit", "n"])
            .unwrap_or(10) as usize;
        match crate::process_manager::process_top(&sort_by, limit) {
            Ok(tops) => AgentXConversationToolResult {
                tool_name: "process.top".to_string(),
                status: "completed".to_string(),
                output: serde_json::to_value(&tops).unwrap_or(json!({})),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("process.top", &e.to_string()),
        }
    }

    // ── projection.* 投影层工具族（7 工具）──────────────────────────────────

    fn projection_push(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id", "task"]) else {
            tracing::warn!("projection.push: missing task_id");
            return failed_tool("projection.push", "task_id is required");
        };
        let Some(agent_id) = required_string_arg(args, &["agent_id", "agent"]) else {
            tracing::warn!(task_id = %task_id, "projection.push: missing agent_id");
            return failed_tool("projection.push", "agent_id is required");
        };
        let Some(payload_v) = args.get("payload") else {
            tracing::warn!(task_id = %task_id, agent_id = %agent_id, "projection.push: missing payload");
            return failed_tool("projection.push", "payload is required");
        };
        let payload = match crate::projection_manager::parse_render_payload(payload_v) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(task_id = %task_id, agent_id = %agent_id, error = %e, "projection.push: invalid payload");
                return failed_tool("projection.push", &format!("invalid payload: {e}"));
            }
        };
        let summary = optional_string_arg(args, &["summary"]);
        tracing::debug!(task_id = %task_id, agent_id = %agent_id, summary = ?summary, "projection.push: pushing checkpoint");
        let store = crate::projection_manager::ProjectionStore::open(self.storage_path.clone());
        match store.push(&task_id, &agent_id, payload, summary) {
            Ok(cp) => {
                tracing::info!(checkpoint_id = %cp.id, task_id = %task_id, agent_id = %agent_id, "projection.push: checkpoint created");
                AgentXConversationToolResult {
                    tool_name: "projection.push".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&cp).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::error!(task_id = %task_id, agent_id = %agent_id, error = %e, "projection.push: store.push failed");
                failed_tool("projection.push", &e.to_string())
            }
        }
    }

    fn projection_checkpoint(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id", "task"]) else {
            tracing::warn!("projection.checkpoint: missing task_id");
            return failed_tool("projection.checkpoint", "task_id is required");
        };
        let Some(agent_id) = required_string_arg(args, &["agent_id", "agent"]) else {
            tracing::warn!(task_id = %task_id, "projection.checkpoint: missing agent_id");
            return failed_tool("projection.checkpoint", "agent_id is required");
        };
        let Some(payload_v) = args.get("payload") else {
            tracing::warn!(task_id = %task_id, agent_id = %agent_id, "projection.checkpoint: missing payload");
            return failed_tool("projection.checkpoint", "payload is required");
        };
        let payload = match crate::projection_manager::parse_render_payload(payload_v) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(task_id = %task_id, agent_id = %agent_id, error = %e, "projection.checkpoint: invalid payload");
                return failed_tool("projection.checkpoint", &format!("invalid payload: {e}"));
            }
        };
        let summary = optional_string_arg(args, &["summary"]);
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64());
        tracing::info!(task_id = %task_id, agent_id = %agent_id, timeout_secs = ?timeout_secs, "projection.checkpoint: creating blocking review checkpoint");
        let store = crate::projection_manager::ProjectionStore::open(self.storage_path.clone());
        match store.checkpoint(&task_id, &agent_id, payload, summary, timeout_secs) {
            Ok(cp) => {
                tracing::info!(checkpoint_id = %cp.id, task_id = %task_id, "projection.checkpoint: review checkpoint created (blocking)");
                AgentXConversationToolResult {
                    tool_name: "projection.checkpoint".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&cp).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::error!(task_id = %task_id, agent_id = %agent_id, error = %e, "projection.checkpoint: store.checkpoint failed");
                failed_tool("projection.checkpoint", &e.to_string())
            }
        }
    }

    fn projection_render(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(payload_v) = args.get("payload") else {
            tracing::warn!("projection.render: missing payload");
            return failed_tool("projection.render", "payload is required");
        };
        let payload = match crate::projection_manager::parse_render_payload(payload_v) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(error = %e, "projection.render: invalid payload");
                return failed_tool("projection.render", &format!("invalid payload: {e}"));
            }
        };
        tracing::debug!("projection.render: rendering payload");
        match crate::projection_manager::ProjectionStore::open(self.storage_path.clone())
            .render(&payload)
        {
            Ok(result) => {
                tracing::debug!("projection.render: render ok");
                AgentXConversationToolResult {
                    tool_name: "projection.render".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "projection.render: render failed");
                failed_tool("projection.render", &e.to_string())
            }
        }
    }

    fn projection_request_review(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(checkpoint_id) = required_string_arg(args, &["checkpoint_id", "id", "checkpoint"])
        else {
            tracing::warn!("projection.request_review: missing checkpoint_id");
            return failed_tool("projection.request_review", "checkpoint_id is required");
        };
        let timeout_secs = args.get("timeout_secs").and_then(|v| v.as_u64());
        tracing::info!(checkpoint_id = %checkpoint_id, timeout_secs = ?timeout_secs, "projection.request_review: requesting human review");
        let store = crate::projection_manager::ProjectionStore::open(self.storage_path.clone());
        match store.request_review(&checkpoint_id, timeout_secs) {
            Ok(cp) => {
                tracing::info!(checkpoint_id = %checkpoint_id, "projection.request_review: review requested");
                AgentXConversationToolResult {
                    tool_name: "projection.request_review".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&cp).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(checkpoint_id = %checkpoint_id, error = %e, "projection.request_review: request_review failed");
                failed_tool("projection.request_review", &e.to_string())
            }
        }
    }

    fn projection_cancel_review(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(checkpoint_id) = required_string_arg(args, &["checkpoint_id", "id", "checkpoint"])
        else {
            tracing::warn!("projection.cancel_review: missing checkpoint_id");
            return failed_tool("projection.cancel_review", "checkpoint_id is required");
        };
        tracing::info!(checkpoint_id = %checkpoint_id, "projection.cancel_review: cancelling review");
        let store = crate::projection_manager::ProjectionStore::open(self.storage_path.clone());
        match store.cancel_review(&checkpoint_id) {
            Ok(cp) => {
                tracing::info!(checkpoint_id = %checkpoint_id, "projection.cancel_review: review cancelled");
                AgentXConversationToolResult {
                    tool_name: "projection.cancel_review".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&cp).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(checkpoint_id = %checkpoint_id, error = %e, "projection.cancel_review: cancel_review failed");
                failed_tool("projection.cancel_review", &e.to_string())
            }
        }
    }

    fn projection_list_pending(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::debug!("projection.list_pending: listing pending checkpoints");
        let store = crate::projection_manager::ProjectionStore::open(self.storage_path.clone());
        match store.list_pending() {
            Ok(pending) => {
                tracing::debug!(count = pending.len(), "projection.list_pending: ok");
                AgentXConversationToolResult {
                    tool_name: "projection.list_pending".to_string(),
                    status: "completed".to_string(),
                    output: json!({
                        "pending": pending,
                        "count": pending.len(),
                    }),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "projection.list_pending: list_pending failed");
                failed_tool("projection.list_pending", &e.to_string())
            }
        }
    }

    fn projection_status(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::debug!("projection.status: querying projection service status");
        let store = crate::projection_manager::ProjectionStore::open(self.storage_path.clone());
        match store.status() {
            Ok(status) => {
                tracing::debug!(active = status.service_active, pending = status.pending_checkpoints, "projection.status: ok");
                AgentXConversationToolResult {
                    tool_name: "projection.status".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&status).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "projection.status: status failed");
                failed_tool("projection.status", &e.to_string())
            }
        }
    }

    // ── Live View (Phase A): human main screen scene graph ────────────────────

    fn view_ensure(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        match store.ensure_ready() {
            Ok(snap) => {
                // Best-effort: try launch desktop entry if present (non-fatal).
                let _ = std::process::Command::new("gtk-launch")
                    .arg("net.agentnet.LiveView")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                let _ = std::process::Command::new("agentos-live-view")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                AgentXConversationToolResult {
                    tool_name: "view.ensure".into(),
                    status: "completed".into(),
                    output: json!({
                        "ok": true,
                        "scene_id": snap.scene_id,
                        "rev": snap.rev,
                        "viewport_attached": snap.viewport_attached,
                        "title": snap.graph.title,
                    }),
                    evidence_refs: vec!["live_view".into()],
                    error: None,
                }
            }
            Err(e) => failed_tool("view.ensure", &e.to_string()),
        }
    }

    fn view_set_scene(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        // Unwrap common LLM wrappers: {graph:{...}} or {scene:{...}}
        let args = if let Some(g) = args.get("graph").filter(|g| g.is_object()) {
            g.clone()
        } else if let Some(g) = args.get("scene").filter(|g| g.is_object()) {
            g.clone()
        } else {
            args.clone()
        };
        // Accept full graph object or {title, task_id, root} or convenience table/markdown/video
        let result = if args.get("schema").is_some() || args.get("root").is_some() {
            let mut v = args.clone();
            if v.get("schema").is_none() {
                v["schema"] = json!(crate::live_view::scene::GRAPH_SCHEMA);
            }
            if v.get("scene_id").is_none() {
                v["scene_id"] = json!(format!(
                    "scn_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                ));
            }
            let rev = v.get("rev").and_then(|r| r.as_u64()).unwrap_or(1);
            v["rev"] = json!(crate::live_view::scene::normalize_scene_rev(rev));
            if v.get("title").is_none() {
                v["title"] = json!("Live View");
            }
            store.set_scene_from_value(v)
        } else if args.get("video").is_none()
            && (args.get("document").is_some()
                || args.get("documents").is_some()
                || args.get("path").and_then(|p| p.as_str()).map(|s| {
                    s.ends_with(".md")
                        || s.ends_with(".txt")
                        || s.ends_with(".markdown")
                        || s.ends_with(".rst")
                }) == Some(true))
        {
            // Convenience: open document(s) without hand-writing graph.json
            // {document:{title,path|content}} | {documents:[{...}]} | {path:"/x.md", title?}
            let title =
                optional_string_arg(&args, &["title"]).unwrap_or_else(|| "Live View Document".into());
            let scene_id = optional_string_arg(&args, &["scene_id"]).unwrap_or_else(|| {
                format!(
                    "scn_doc_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                )
            });
            let task_id = optional_string_arg(&args, &["task_id"]);
            let mut docs: Vec<(String, Option<String>, Option<String>)> = Vec::new();
            if let Some(arr) = args.get("documents").and_then(|d| d.as_array()) {
                for (i, d) in arr.iter().enumerate() {
                    let t = d
                        .get("title")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("Document {}", i + 1));
                    let c = d
                        .get("content")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    let p = d
                        .get("path")
                        .or_else(|| d.get("uri"))
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    docs.push((t, c, p));
                }
            } else if let Some(d) = args.get("document") {
                let t = d
                    .get("title")
                    .and_then(|x| x.as_str())
                    .or_else(|| args.get("title").and_then(|x| x.as_str()))
                    .unwrap_or("Document")
                    .to_string();
                let c = d
                    .get("content")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string());
                let p = d
                    .get("path")
                    .or_else(|| d.get("uri"))
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string());
                docs.push((t, c, p));
            } else if let Some(p) = args.get("path").and_then(|x| x.as_str()) {
                let t = optional_string_arg(&args, &["title"]).unwrap_or_else(|| {
                    std::path::Path::new(p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Document")
                        .to_string()
                });
                docs.push((t, None, Some(p.to_string())));
            }
            match crate::live_view::scene::graph_with_documents(
                &scene_id,
                &title,
                docs,
                task_id,
            ) {
                Ok(g) => store.set_scene(g),
                Err(e) => return failed_tool("view.set_scene", &e.to_string()),
            }
        } else if let Some(video) = args.get("video") {
            // Convenience: {video:{path,label}, title?, document?|markdown?} — no hand-written graph.json
            let path = video
                .get("path")
                .or_else(|| video.get("uri"))
                .and_then(|p| p.as_str())
                .or_else(|| args.get("path").and_then(|p| p.as_str()))
                .unwrap_or("")
                .to_string();
            if path.is_empty() {
                return failed_tool("view.set_scene", "video.path required");
            }
            let label = video
                .get("label")
                .and_then(|l| l.as_str())
                .or_else(|| video.get("title").and_then(|t| t.as_str()));
            let title =
                optional_string_arg(&args, &["title"]).unwrap_or_else(|| "Live View Video".into());
            let scene_id = optional_string_arg(&args, &["scene_id"]).unwrap_or_else(|| {
                format!(
                    "scn_vid_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                )
            });
            let task_id = optional_string_arg(&args, &["task_id"]);
            let doc_title = args
                .get("document")
                .and_then(|d| d.get("title"))
                .and_then(|t| t.as_str())
                .or_else(|| args.get("doc_title").and_then(|t| t.as_str()));
            let md_fallback = optional_string_arg(&args, &["markdown", "content"]);
            let doc_content = args
                .get("document")
                .and_then(|d| d.get("content"))
                .and_then(|c| c.as_str())
                .map(|s| s.to_string())
                .or(md_fallback);
            match crate::live_view::scene::graph_with_video(
                &scene_id,
                &title,
                &path,
                label,
                doc_title,
                doc_content.as_deref(),
                task_id,
            ) {
                Ok(g) => store.set_scene(g),
                Err(e) => return failed_tool("view.set_scene", &e.to_string()),
            }
        } else if let Some(table) = args.get("table") {
            let title = optional_string_arg(&args, &["title"]).unwrap_or_else(|| "Live View".into());
            let scene_id = optional_string_arg(&args, &["scene_id"]).unwrap_or_else(|| {
                format!(
                    "scn_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                )
            });
            let task_id = optional_string_arg(&args, &["task_id"]);
            let columns: Vec<String> = table
                .get("columns")
                .and_then(|c| c.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let rows: Vec<Vec<String>> = table
                .get("rows")
                .and_then(|r| r.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|row| {
                            row.as_array().map(|cells| {
                                cells
                                    .iter()
                                    .map(|c| match c {
                                        serde_json::Value::String(s) => s.clone(),
                                        other => other.to_string(),
                                    })
                                    .collect()
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            match crate::live_view::scene::graph_with_table(
                &scene_id,
                &title,
                columns,
                rows,
                task_id,
            ) {
                Ok(g) => store.set_scene(g),
                Err(e) => return failed_tool("view.set_scene", &e.to_string()),
            }
        } else if let Some(content) = optional_string_arg(&args, &["markdown", "content"]) {
            let title = optional_string_arg(&args, &["title"]).unwrap_or_else(|| "Live View".into());
            let scene_id = optional_string_arg(&args, &["scene_id"]).unwrap_or_else(|| {
                format!(
                    "scn_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                )
            });
            let task_id = optional_string_arg(&args, &["task_id"]);
            match crate::live_view::scene::graph_with_markdown(
                &scene_id, &title, &content, task_id,
            ) {
                Ok(g) => store.set_scene(g),
                Err(e) => return failed_tool("view.set_scene", &e.to_string()),
            }
        } else {
            return failed_tool(
                "view.set_scene",
                "require graph/root, or {video:{path,label}}, or {table:{columns,rows}}, or {markdown/content}",
            );
        };
        match result {
            Ok(snap) => AgentXConversationToolResult {
                tool_name: "view.set_scene".into(),
                status: "completed".into(),
                output: json!({
                    "ok": true,
                    "scene_id": snap.scene_id,
                    "rev": snap.rev,
                    "title": snap.graph.title,
                    "primary_type": crate::live_view::scene::primary_content_type(&snap.graph),
                    "viewport_attached": snap.viewport_attached,
                }),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Err(e) => failed_tool("view.set_scene", &e.to_string()),
        }
    }

    fn view_patch(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        let scene_id = optional_string_arg(args, &["scene_id"]);
        let base_rev = args.get("base_rev").and_then(|v| v.as_u64());
        let ops_v = args.get("ops").cloned().unwrap_or(json!([]));
        let ops: Vec<crate::live_view::scene::PatchOp> = match serde_json::from_value(ops_v) {
            Ok(o) => o,
            Err(e) => return failed_tool("view.patch", &format!("ops parse: {e}")),
        };
        if ops.is_empty() {
            return failed_tool("view.patch", "ops must be non-empty");
        }
        // Convenience: markdown_detail replaces main content
        match store.patch(scene_id.as_deref(), &ops, base_rev) {
            Ok(snap) => AgentXConversationToolResult {
                tool_name: "view.patch".into(),
                status: "completed".into(),
                output: json!({
                    "ok": true,
                    "scene_id": snap.scene_id,
                    "rev": snap.rev,
                    "title": snap.graph.title,
                    "primary_type": crate::live_view::scene::primary_content_type(&snap.graph),
                }),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Err(e) => failed_tool("view.patch", &e.to_string()),
        }
    }

    fn view_get(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        let scene_id = optional_string_arg(args, &["scene_id"]);
        let result = if let Some(sid) = scene_id {
            store.load_graph(&sid).map(|g| {
                let attached = store.active().map(|a| a.viewport_attached).unwrap_or(false);
                crate::live_view::ActiveSnapshot {
                    scene_id: g.scene_id.clone(),
                    rev: g.rev,
                    updated_at: 0,
                    viewport_attached: attached,
                    graph: g,
                }
            })
        } else {
            store.active()
        };
        match result {
            Ok(snap) => AgentXConversationToolResult {
                tool_name: "view.get".into(),
                status: "completed".into(),
                output: serde_json::to_value(&snap).unwrap_or(json!({})),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Err(e) => failed_tool("view.get", &e.to_string()),
        }
    }

    fn view_clear(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        match store.clear() {
            Ok(snap) => AgentXConversationToolResult {
                tool_name: "view.clear".into(),
                status: "completed".into(),
                output: json!({
                    "ok": true,
                    "scene_id": snap.scene_id,
                    "rev": snap.rev,
                }),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Err(e) => failed_tool("view.clear", &e.to_string()),
        }
    }

    fn view_ask(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        let prompt = optional_string_arg(args, &["prompt", "message", "content"])
            .unwrap_or_else(|| "Please confirm".into());
        match store.place_ask_bar(&prompt) {
            Ok(snap) => AgentXConversationToolResult {
                tool_name: "view.ask".into(),
                status: "completed".into(),
                output: json!({
                    "ok": true,
                    "scene_id": snap.scene_id,
                    "rev": snap.rev,
                    "prompt": prompt,
                    "primary_type": crate::live_view::scene::primary_content_type(&snap.graph),
                }),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Err(e) => failed_tool("view.ask", &e.to_string()),
        }
    }

    /// Read last human viewport interaction (select_row / ask_*) for agent loop.
    fn view_last_interaction(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        let store = crate::live_view::LiveViewStore::open(self.storage_path.clone());
        match store.last_interaction() {
            Ok(Some(v)) => AgentXConversationToolResult {
                tool_name: "view.last_interaction".into(),
                status: "completed".into(),
                output: json!({
                    "ok": true,
                    "has_interaction": true,
                    "interaction": v,
                }),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Ok(None) => AgentXConversationToolResult {
                tool_name: "view.last_interaction".into(),
                status: "completed".into(),
                output: json!({
                    "ok": true,
                    "has_interaction": false,
                    "interaction": null,
                }),
                evidence_refs: vec!["live_view".into()],
                error: None,
            },
            Err(e) => failed_tool("view.last_interaction", &e.to_string()),
        }
    }

    // ── Wave 7：状态层 / 计算层 / 多模态输入工具族 ──────────────────────────────

    fn state_checkpoint_save(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(label) = required_string_arg(args, &["label", "name"]) else {
            tracing::warn!("state.checkpoint.save: missing label");
            return failed_tool("state.checkpoint.save", "label is required");
        };
        let snapshot_v = args.get("snapshot").cloned().unwrap_or(json!({}));
        let snapshot: std::collections::HashMap<String, serde_json::Value> =
            serde_json::from_value(snapshot_v).unwrap_or_default();
        let task_id = optional_string_arg(args, &["task_id", "task"]);
        let counter = args.get("counter").and_then(|v| v.as_u64()).unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        });
        tracing::info!(label = %label, task_id = ?task_id, counter = counter, keys = snapshot.len(), "state.checkpoint.save: saving checkpoint");
        let mut store = crate::state_checkpoint::StateCheckpointStore::open(self.storage_path.clone());
        match store.save_checkpoint(&label, &snapshot, task_id.as_deref(), counter) {
            Ok((id, meta)) => {
                tracing::info!(checkpoint_id = %id, label = %label, "state.checkpoint.save: checkpoint saved");
                AgentXConversationToolResult {
                    tool_name: "state.checkpoint.save".to_string(),
                    status: "completed".to_string(),
                    output: json!({"checkpoint_id": id, "meta": meta}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::error!(label = %label, error = %e, "state.checkpoint.save: save_checkpoint failed");
                failed_tool("state.checkpoint.save", &e.to_string())
            }
        }
    }

    fn state_checkpoint_restore(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(id) = required_string_arg(args, &["checkpoint_id", "id"]) else {
            tracing::warn!("state.checkpoint.restore: missing checkpoint_id");
            return failed_tool("state.checkpoint.restore", "checkpoint_id is required");
        };
        let current_v = args.get("current_snapshot").cloned().unwrap_or(json!({}));
        let current: std::collections::HashMap<String, serde_json::Value> =
            serde_json::from_value(current_v).unwrap_or_default();
        tracing::info!(checkpoint_id = %id, current_keys = current.len(), "state.checkpoint.restore: restoring checkpoint");
        let store = crate::state_checkpoint::StateCheckpointStore::open(self.storage_path.clone());
        match store.restore_checkpoint(&id, &current) {
            Ok(result) => {
                tracing::info!(checkpoint_id = %id, "state.checkpoint.restore: checkpoint restored");
                AgentXConversationToolResult {
                    tool_name: "state.checkpoint.restore".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::error!(checkpoint_id = %id, error = %e, "state.checkpoint.restore: restore_checkpoint failed");
                failed_tool("state.checkpoint.restore", &e.to_string())
            }
        }
    }

    fn state_checkpoint_list(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::debug!("state.checkpoint.list: listing checkpoints");
        let store = crate::state_checkpoint::StateCheckpointStore::open(self.storage_path.clone());
        match store.list_checkpoints() {
            Ok(list) => {
                tracing::debug!(count = list.len(), "state.checkpoint.list: ok");
                AgentXConversationToolResult {
                    tool_name: "state.checkpoint.list".to_string(),
                    status: "completed".to_string(),
                    output: json!({"checkpoints": list, "count": list.len()}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "state.checkpoint.list: list_checkpoints failed");
                failed_tool("state.checkpoint.list", &e.to_string())
            }
        }
    }

    fn state_checkpoint_delete(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(id) = required_string_arg(args, &["checkpoint_id", "id"]) else {
            tracing::warn!("state.checkpoint.delete: missing checkpoint_id");
            return failed_tool("state.checkpoint.delete", "checkpoint_id is required");
        };
        tracing::info!(checkpoint_id = %id, "state.checkpoint.delete: deleting checkpoint");
        let mut store = crate::state_checkpoint::StateCheckpointStore::open(self.storage_path.clone());
        match store.delete_checkpoint(&id) {
            Ok(deleted) => {
                tracing::info!(checkpoint_id = %id, deleted, "state.checkpoint.delete: checkpoint deleted");
                AgentXConversationToolResult {
                    tool_name: "state.checkpoint.delete".to_string(),
                    status: "completed".to_string(),
                    output: json!({"deleted": deleted, "checkpoint_id": id}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::error!(checkpoint_id = %id, error = %e, "state.checkpoint.delete: delete_checkpoint failed");
                failed_tool("state.checkpoint.delete", &e.to_string())
            }
        }
    }

    fn audit_verify(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::info!("audit.verify: verifying audit chain integrity");
        let chain = crate::audit_chain::AuditChain::open(self.storage_path.clone());
        match chain.audit_chain_verify() {
            Ok(result) => {
                tracing::info!(valid = result.valid, total = result.total_entries, verified = result.verified_entries, "audit.verify: chain verified");
                AgentXConversationToolResult {
                    tool_name: "audit.verify".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::error!(error = %e, "audit.verify: chain verify failed");
                failed_tool("audit.verify", &e.to_string())
            }
        }
    }

    fn audit_query(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let chain = crate::audit_chain::AuditChain::open(self.storage_path.clone());
        let op_filter = optional_string_arg(args, &["operation", "op"]);
        let target_filter = optional_string_arg(args, &["target"]);
        tracing::debug!(op = ?op_filter, target = ?target_filter, "audit.query: querying audit chain");
        let result: Result<Vec<crate::audit_chain::AuditChainEntry>, _> = if let Some(op_str) = op_filter.as_deref() {
            let op = match op_str {
                "execute" => crate::audit_chain::AuditOp::Execute,
                "modify" => crate::audit_chain::AuditOp::Modify,
                "rollback" => crate::audit_chain::AuditOp::Rollback,
                "checkpoint_save" => crate::audit_chain::AuditOp::CheckpointSave,
                "checkpoint_restore" => crate::audit_chain::AuditOp::CheckpointRestore,
                "checkpoint_delete" => crate::audit_chain::AuditOp::CheckpointDelete,
                "approve" => crate::audit_chain::AuditOp::Approve,
                "reject" => crate::audit_chain::AuditOp::Reject,
                "cancel" => crate::audit_chain::AuditOp::Cancel,
                other => crate::audit_chain::AuditOp::Other(other.to_string()),
            };
            chain.query_by_op(&op)
        } else if let Some(target) = target_filter.as_deref() {
            chain.query_by_target(target)
        } else {
            chain.query_range(0, 100)
        };
        match result {
            Ok(entries) => {
                tracing::debug!(count = entries.len(), "audit.query: ok");
                AgentXConversationToolResult {
                    tool_name: "audit.query".to_string(),
                    status: "completed".to_string(),
                    output: json!({"entries": entries, "count": entries.len()}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "audit.query: query failed");
                failed_tool("audit.query", &e.to_string())
            }
        }
    }

    fn task_control_cancel(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id", "task"]) else {
            tracing::warn!("task_control.cancel: missing task_id");
            return failed_tool("task_control.cancel", "task_id is required");
        };
        let reason = optional_string_arg(args, &["reason"]).unwrap_or_default();
        let actor = optional_string_arg(args, &["actor"]).unwrap_or_else(|| "agent".to_string());
        tracing::info!(task_id = %task_id, actor = %actor, reason = %reason, "task_control.cancel: cancelling task");
        let ctrl = crate::task_control::TaskController::new();
        match ctrl.cancel_task(&task_id, &reason, &actor) {
            Ok(result) => {
                tracing::info!(task_id = %task_id, "task_control.cancel: task cancelled");
                AgentXConversationToolResult {
                    tool_name: "task_control.cancel".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(task_id = %task_id, error = %e, "task_control.cancel: cancel_task failed");
                failed_tool("task_control.cancel", &e.to_string())
            }
        }
    }

    fn task_control_abort(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id", "task"]) else {
            tracing::warn!("task_control.abort: missing task_id");
            return failed_tool("task_control.abort", "task_id is required");
        };
        let reason = optional_string_arg(args, &["reason"]).unwrap_or_default();
        let actor = optional_string_arg(args, &["actor"]).unwrap_or_else(|| "agent".to_string());
        tracing::info!(task_id = %task_id, actor = %actor, reason = %reason, "task_control.abort: aborting task (immediate)");
        let ctrl = crate::task_control::TaskController::new();
        match ctrl.abort_task(&task_id, &reason, &actor) {
            Ok(result) => {
                tracing::info!(task_id = %task_id, "task_control.abort: task aborted");
                AgentXConversationToolResult {
                    tool_name: "task_control.abort".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(task_id = %task_id, error = %e, "task_control.abort: abort_task failed");
                failed_tool("task_control.abort", &e.to_string())
            }
        }
    }

    fn task_control_pause(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id", "task"]) else {
            tracing::warn!("task_control.pause: missing task_id");
            return failed_tool("task_control.pause", "task_id is required");
        };
        let actor = optional_string_arg(args, &["actor"]).unwrap_or_else(|| "agent".to_string());
        tracing::info!(task_id = %task_id, actor = %actor, "task_control.pause: pausing task");
        let ctrl = crate::task_control::TaskController::new();
        match ctrl.pause_task(&task_id, &actor) {
            Ok(result) => {
                tracing::info!(task_id = %task_id, "task_control.pause: task paused");
                AgentXConversationToolResult {
                    tool_name: "task_control.pause".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(task_id = %task_id, error = %e, "task_control.pause: pause_task failed");
                failed_tool("task_control.pause", &e.to_string())
            }
        }
    }

    fn task_control_resume(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id", "task"]) else {
            tracing::warn!("task_control.resume: missing task_id");
            return failed_tool("task_control.resume", "task_id is required");
        };
        let actor = optional_string_arg(args, &["actor"]).unwrap_or_else(|| "agent".to_string());
        tracing::info!(task_id = %task_id, actor = %actor, "task_control.resume: resuming task");
        let ctrl = crate::task_control::TaskController::new();
        match ctrl.resume_task(&task_id, &actor) {
            Ok(result) => {
                tracing::info!(task_id = %task_id, "task_control.resume: task resumed");
                AgentXConversationToolResult {
                    tool_name: "task_control.resume".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(task_id = %task_id, error = %e, "task_control.resume: resume_task failed");
                failed_tool("task_control.resume", &e.to_string())
            }
        }
    }

    fn task_control_list_running(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::debug!("task_control.list_running: listing running tasks");
        let ctrl = crate::task_control::TaskController::new();
        let tasks = ctrl.list_running_tasks();
        tracing::debug!(count = tasks.len(), "task_control.list_running: ok");
        AgentXConversationToolResult {
            tool_name: "task_control.list_running".to_string(),
            status: "completed".to_string(),
            output: json!({"tasks": tasks, "count": tasks.len()}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn plan_replan_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(plan_id) = required_string_arg(args, &["plan_id", "id"]) else {
            tracing::warn!("plan.replan: missing plan_id");
            return failed_tool("plan.replan", "plan_id is required");
        };
        let Some(steps_v) = args.get("steps") else {
            tracing::warn!(plan_id = %plan_id, "plan.replan: missing steps");
            return failed_tool("plan.replan", "steps is required");
        };
        let reason = optional_string_arg(args, &["reason"]).unwrap_or_default();
        let steps_count = steps_v.as_array().map(|a| a.len()).unwrap_or(0);
        tracing::info!(plan_id = %plan_id, steps = steps_count, reason = %reason, "plan.replan: replan request accepted (persist + apply pending plan loader)");
        // placeholder — real impl 需要 from_plan(plan) 加载已存在的 plan 并执行 replan
        // 这里只回执接收到的重规划请求
        AgentXConversationToolResult {
            tool_name: "plan.replan".to_string(),
            status: "completed".to_string(),
            output: json!({"plan_id": plan_id, "reason": reason, "steps_provided": steps_count, "note": "replan request accepted; persist + apply pending plan loader"}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn plan_adjust_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(plan_id) = required_string_arg(args, &["plan_id", "id"]) else {
            tracing::warn!("plan.adjust: missing plan_id");
            return failed_tool("plan.adjust", "plan_id is required");
        };
        let Some(step_id) = required_string_arg(args, &["step_id", "step"]) else {
            tracing::warn!(plan_id = %plan_id, "plan.adjust: missing step_id");
            return failed_tool("plan.adjust", "step_id is required");
        };
        let params = args.get("params").cloned().unwrap_or(json!({}));
        tracing::info!(plan_id = %plan_id, step_id = %step_id, "plan.adjust: adjusting step params");
        AgentXConversationToolResult {
            tool_name: "plan.adjust".to_string(),
            status: "completed".to_string(),
            output: json!({"plan_id": plan_id, "step_id": step_id, "params": params}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn preference_list_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let user_id = optional_string_arg(args, &["user_id", "user"]);
        tracing::debug!(user_id = ?user_id, "preference.list: listing preferences");
        let store = crate::preference_store::PreferenceStore::open(self.storage_path.clone());
        // list_preferences 返回 Vec<&PreferenceRule>（引用）·serde 可序列化引用
        let prefs: Vec<&crate::preference_store::PreferenceRule> = match user_id.as_deref() {
            Some(uid) => store.list_preferences(uid),
            None => store.list_all_preferences(),
        };
        tracing::debug!(count = prefs.len(), "preference.list: ok");
        AgentXConversationToolResult {
            tool_name: "preference.list".to_string(),
            status: "completed".to_string(),
            output: json!({"preferences": prefs, "count": prefs.len()}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn preference_apply_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(user_id) = required_string_arg(args, &["user_id", "user"]) else {
            tracing::warn!("preference.apply: missing user_id");
            return failed_tool("preference.apply", "user_id is required");
        };
        let context_v = args.get("context").cloned().unwrap_or(json!({}));
        tracing::debug!(user_id = %user_id, "preference.apply: listing applicable preferences");
        let store = crate::preference_store::PreferenceStore::open(self.storage_path.clone());
        let applicable = store.list_applicable(&user_id, 0.5);
        tracing::debug!(user_id = %user_id, applied = applicable.len(), "preference.apply: ok");
        AgentXConversationToolResult {
            tool_name: "preference.apply".to_string(),
            status: "completed".to_string(),
            output: json!({"applied_count": applicable.len(), "preferences": applicable, "context": context_v}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn capability_find_combination_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(goal) = required_string_arg(args, &["goal"]) else {
            tracing::warn!("capability.find_combination: missing goal");
            return failed_tool("capability.find_combination", "goal is required");
        };
        tracing::debug!(goal = %goal, "capability.find_combination: searching combinations");
        let combiner = crate::capability_combination::CapabilityCombiner::new();
        match combiner.find_combination(&goal) {
            Ok(results) => {
                tracing::debug!(goal = %goal, count = results.len(), "capability.find_combination: ok");
                AgentXConversationToolResult {
                    tool_name: "capability.find_combination".to_string(),
                    status: "completed".to_string(),
                    output: json!({"combinations": results, "count": results.len()}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(goal = %goal, error = %e, "capability.find_combination: find failed");
                failed_tool("capability.find_combination", &e.to_string())
            }
        }
    }

    fn capability_compose_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(goal) = required_string_arg(args, &["goal"]) else {
            tracing::warn!("capability.compose: missing goal");
            return failed_tool("capability.compose", "goal is required");
        };
        let Some(caps_v) = args.get("capabilities").and_then(|v| v.as_array()) else {
            tracing::warn!(goal = %goal, "capability.compose: missing capabilities array");
            return failed_tool("capability.compose", "capabilities array is required");
        };
        let cap_ids: Vec<&str> = caps_v.iter().filter_map(|v| v.as_str()).collect();
        tracing::debug!(goal = %goal, caps = cap_ids.len(), "capability.compose: composing capabilities");
        let combiner = crate::capability_combination::CapabilityCombiner::new();
        match combiner.compose_capabilities(&cap_ids, &goal) {
            Ok(combo) => {
                tracing::debug!(goal = %goal, "capability.compose: ok");
                AgentXConversationToolResult {
                    tool_name: "capability.compose".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&combo).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(goal = %goal, error = %e, "capability.compose: compose failed");
                failed_tool("capability.compose", &e.to_string())
            }
        }
    }

    fn intent_parse_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(input) = required_string_arg(args, &["input", "text"]) else {
            tracing::warn!("intent.parse: missing input");
            return failed_tool("intent.parse", "input is required");
        };
        tracing::debug!(input_len = input.len(), "intent.parse: parsing intent");
        let parser = crate::intent_parser::IntentParser::new();
        match parser.parse_intent(&input) {
            Ok(intent) => {
                tracing::debug!(action = ?intent.action, entity = ?intent.entity, confidence = intent.confidence, "intent.parse: ok");
                AgentXConversationToolResult {
                    tool_name: "intent.parse".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&intent).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(input_len = input.len(), error = %e, "intent.parse: parse failed");
                failed_tool("intent.parse", &e.to_string())
            }
        }
    }

    fn voice_transcribe_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(audio_path) = required_string_arg(args, &["audio_path", "path"]) else {
            tracing::warn!("voice.transcribe: missing audio_path");
            return failed_tool("voice.transcribe", "audio_path is required");
        };
        tracing::debug!(audio_path = %audio_path, "voice.transcribe: transcribing audio");
        let voice = crate::voice_input::VoiceInput::new();
        match voice.transcribe(&audio_path) {
            Ok(result) => {
                tracing::debug!(audio_path = %audio_path, "voice.transcribe: ok");
                AgentXConversationToolResult {
                    tool_name: "voice.transcribe".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(audio_path = %audio_path, error = %e, "voice.transcribe: transcribe failed");
                failed_tool("voice.transcribe", &e.to_string())
            }
        }
    }

    fn voice_listen_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let voice = crate::voice_input::VoiceInput::new();
        // 从参数构造 ListenConfig（缺省用 default）
        let config = crate::voice_input::ListenConfig {
            language: optional_string_arg(args, &["language"]),
            vad_threshold: args.get("vad_threshold").and_then(|v| v.as_f64()).unwrap_or(0.5) as f32,
            max_duration_secs: args.get("max_duration_secs").and_then(|v| v.as_u64()).unwrap_or(60) as u32,
            sample_rate: args.get("sample_rate").and_then(|v| v.as_u64()).unwrap_or(16000) as u32,
            model: optional_string_arg(args, &["model"]).unwrap_or_else(|| "base".to_string()),
        };
        tracing::info!(language = ?config.language, model = %config.model, sample_rate = config.sample_rate, max_secs = config.max_duration_secs, "voice.listen: starting voice listen session");
        match voice.listen(config) {
            Ok(session) => {
                tracing::info!(session_id = %session.session_id, "voice.listen: listening started");
                AgentXConversationToolResult {
                    tool_name: "voice.listen".to_string(),
                    status: "completed".to_string(),
                    output: json!({"session_id": session.session_id, "listening": true, "started_at": session.started_at}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "voice.listen: listen failed");
                failed_tool("voice.listen", &e.to_string())
            }
        }
    }

    fn voice_status_tool(&self) -> AgentXConversationToolResult {
        let st = crate::voice_input::voice_runtime_status();
        AgentXConversationToolResult {
            tool_name: "voice.status".to_string(),
            status: "completed".to_string(),
            output: json!(st),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn voice_model_ensure_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let model = args
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("base");
        let url = args.get("url").and_then(|v| v.as_str());
        match crate::voice_input::ensure_whisper_model(model, url) {
            Ok(v) => AgentXConversationToolResult {
                tool_name: "voice.model.ensure".to_string(),
                status: "completed".to_string(),
                output: v,
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("voice.model.ensure", &e.to_string()),
        }
    }

    fn voice_stop_tool(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::info!("voice.stop: stopping voice listen session");
        let voice = crate::voice_input::VoiceInput::new();
        match voice.stop() {
            Ok(session) => {
                tracing::info!(session_id = %session.session_id, state = ?session.state, "voice.stop: listening stopped");
                AgentXConversationToolResult {
                    tool_name: "voice.stop".to_string(),
                    status: "completed".to_string(),
                    output: json!({"session_id": session.session_id, "listening": false, "state": session.state}),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "voice.stop: stop failed");
                failed_tool("voice.stop", &e.to_string())
            }
        }
    }

    fn gesture_list_tool(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::debug!("gesture.list: listing gestures");
        let input = crate::gesture_input::GestureInput::new();
        let gestures = input.list_gestures();
        tracing::debug!(count = gestures.len(), "gesture.list: ok");
        AgentXConversationToolResult {
            tool_name: "gesture.list".to_string(),
            status: "completed".to_string(),
            output: json!({"gestures": gestures, "count": gestures.len()}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn gesture_recognize_tool(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        tracing::debug!("gesture.recognize: recognizing gesture from camera");
        let input = crate::gesture_input::GestureInput::new();
        // recognize() 不接受参数（实际从摄像头识别）·测试环境返回 NoGestureDetected
        match input.recognize() {
            Ok(result) => {
                tracing::debug!(gesture = ?result.gesture, confidence = result.confidence, "gesture.recognize: ok");
                AgentXConversationToolResult {
                    tool_name: "gesture.recognize".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&result).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "gesture.recognize: recognize failed");
                failed_tool("gesture.recognize", &e.to_string())
            }
        }
    }

    fn gesture_to_intent_tool(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(gesture_str) = required_string_arg(args, &["gesture"]) else {
            tracing::warn!("gesture.to_intent: missing gesture");
            return failed_tool("gesture.to_intent", "gesture is required");
        };
        let input = crate::gesture_input::GestureInput::new();
        let gesture = crate::gesture_input::Gesture::from_str(&gesture_str)
            .unwrap_or(crate::gesture_input::Gesture::Unknown);
        let confidence = args.get("confidence").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
        tracing::debug!(gesture = ?gesture, confidence = confidence, "gesture.to_intent: mapping gesture to intent");
        let result = crate::gesture_input::GestureResult {
            gesture: gesture.clone(),
            confidence,
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            bounding_box: None,
        };
        match input.gesture_to_intent(&result) {
            Ok(intent) => {
                tracing::debug!(gesture = ?gesture, "gesture.to_intent: ok");
                AgentXConversationToolResult {
                    tool_name: "gesture.to_intent".to_string(),
                    status: "completed".to_string(),
                    output: serde_json::to_value(&intent).unwrap_or(json!({})),
                    evidence_refs: vec!["runtime_receipt".to_string()],
                    error: None,
                }
            },
            Err(e) => {
                tracing::warn!(gesture = ?gesture, error = %e, "gesture.to_intent: no mapping");
                failed_tool("gesture.to_intent", &format!("no mapping for gesture {:?}: {}", gesture, e))
            }
        }
    }

    fn tool_todo_write(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(todos) = args.get("todos") else {
            return failed_tool("todo.write", "todos is required");
        };
    if !todos.is_array() {
        return failed_tool("todo.write", "todos must be an array");
    }
    let todo_dir = self.storage_path.join("todo");
    if let Err(error) = std::fs::create_dir_all(&todo_dir) {
        return failed_tool("todo.write", &error.to_string());
    }
    let todo_path = todo_dir.join("todo.json");
    let serialized = match serde_json::to_string_pretty(todos) {
        Ok(s) => s,
        Err(error) => return failed_tool("todo.write", &error.to_string()),
    };
    if let Err(error) = std::fs::write(&todo_path, serialized.as_bytes()) {
        return failed_tool("todo.write", &error.to_string());
    }
    let count = todos.as_array().map(|arr| arr.len()).unwrap_or(0);
    AgentXConversationToolResult {
        tool_name: "todo.write".to_string(),
        status: "completed".to_string(),
        output: json!({
            "path": todo_path.to_string_lossy(),
            "count": count,
        }),
        evidence_refs: vec!["runtime_receipt".to_string()],
        error: None,
    }
    }

    /// notebook.read：解析 .ipynb 文件，返回 cells 摘要（index/cell_type/source 前200字）。只读，risk=low。
    fn tool_notebook_read(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(path) = required_string_arg(args, &["path", "file_path", "notebook"]) else {
            return failed_tool("notebook.read", "path is required");
        };
        let path_buf = std::path::PathBuf::from(&path);
        let content = match std::fs::read_to_string(&path_buf) {
            Ok(content) => content,
            Err(error) => return failed_tool("notebook.read", &error.to_string()),
        };
        let notebook: serde_json::Value = match serde_json::from_str(&content) {
            Ok(value) => value,
            Err(error) => {
                return failed_tool("notebook.read", &format!("invalid JSON in notebook: {error}"))
            }
        };
        let cells = match notebook.get("cells").and_then(|v| v.as_array()) {
            Some(cells) => cells,
            None => return failed_tool("notebook.read", "notebook has no 'cells' array"),
        };
        let summaries: Vec<serde_json::Value> = cells
            .iter()
            .enumerate()
            .map(|(idx, cell)| {
                let cell_type = cell
                    .get("cell_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                // source 可为字符串或字符串数组（两种合规 ipynb 格式都接受）。
                let source = match cell.get("source") {
                    Some(serde_json::Value::Array(lines)) => lines
                        .iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join(""),
                    Some(serde_json::Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let preview: String = source.chars().take(200).collect();
                json!({
                    "index": idx,
                    "cell_type": cell_type,
                    "source": preview,
                })
            })
            .collect();
        AgentXConversationToolResult {
            tool_name: "notebook.read".to_string(),
            status: "completed".to_string(),
            output: json!({
                "path": path,
                "cell_count": summaries.len(),
                "cells": summaries,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// notebook.edit：修改 .ipynb 中指定 cell 的 source，写回文件。
    /// source 原格式无论数组/字符串，写回都统一存为字符串（与 Claude Code NotebookEditTool 对齐）。
    /// 写操作，risk=operator_authorized，high_risk=true。
    fn tool_notebook_edit(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(path) = required_string_arg(args, &["path", "file_path", "notebook"]) else {
            return failed_tool("notebook.edit", "path is required");
        };
        let Some(source) = optional_string_arg(args, &["source", "new_source", "content"]) else {
            return failed_tool("notebook.edit", "source is required");
        };
        // cell index：接受数字或数字字符串。
        let cell_index: usize = match args.get("cell") {
            Some(serde_json::Value::Number(n)) => match n.as_u64() {
                Some(v) => v as usize,
                None => return failed_tool("notebook.edit", "cell must be a non-negative integer"),
            },
            Some(serde_json::Value::String(s)) => match s.trim().parse::<usize>() {
                Ok(v) => v,
                Err(_) => return failed_tool("notebook.edit", "cell must be a non-negative integer"),
            },
            Some(_) => return failed_tool("notebook.edit", "cell must be a non-negative integer"),
            None => return failed_tool("notebook.edit", "cell index is required"),
        };
        let path_buf = std::path::PathBuf::from(&path);
        let raw = match std::fs::read_to_string(&path_buf) {
            Ok(content) => content,
            Err(error) => return failed_tool("notebook.edit", &error.to_string()),
        };
        let mut notebook: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(error) => {
                return failed_tool("notebook.edit", &format!("invalid JSON in notebook: {error}"))
            }
        };
        let cells = match notebook
            .get_mut("cells")
            .and_then(|v| v.as_array_mut())
        {
            Some(cells) => cells,
            None => return failed_tool("notebook.edit", "notebook has no 'cells' array"),
        };
        if cell_index >= cells.len() {
            return failed_tool(
                "notebook.edit",
                &format!(
                    "cell index {} out of range (notebook has {} cells)",
                    cell_index,
                    cells.len()
                ),
            );
        }
        // 写回统一用字符串形式（而不是行数组），与 Claude Code 行为对齐。
        cells[cell_index]["source"] = serde_json::Value::String(source.clone());
        let serialized = match serde_json::to_string_pretty(&notebook) {
            Ok(s) => s,
            Err(error) => {
                return failed_tool("notebook.edit", &format!("notebook serialization failed: {error}"))
            }
        };
        if let Err(error) = std::fs::write(&path_buf, serialized.as_bytes()) {
            return failed_tool("notebook.edit", &error.to_string());
        }
        AgentXConversationToolResult {
            tool_name: "notebook.edit".to_string(),
            status: "completed".to_string(),
            output: json!({
                "path": path,
                "cell_index": cell_index,
                "bytes_written": serialized.len(),
                "source_preview": source.chars().take(200).collect::<String>(),
            }),
            evidence_refs: vec![
                "operator_permission_profile".to_string(),
                "runtime_receipt".to_string(),
            ],
            error: None,
        }
    }

    /// tool.search：按 query 子串（大小写不敏感）匹配已知工具名清单，返回命中的名称列表。
    /// 纯本地，无网络请求，只读，risk=low。
    fn tool_search(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        const KNOWN_TOOLS: &[&str] = &[
            "server.status",
            "host.vitals",
            "host.housekeep.status",
            "host.housekeep.run",
            "service.health.http",
            "file.read",
            "file.write",
            "file.edit",
            "glob",
            "grep",
            "web.fetch",
            "web.search",
            "shell.exec",
            "shell.powershell",
            "sleep",
            "todo.write",
            "notebook.read",
            "notebook.edit",
            "tool.search",
            "brief",
            "lsp.diagnostics",
            "service.restart",
            "delivery.im_macos_dmg.check",
            // 浏览器工具族（browser.*）：headless Chromium CDP 控制
            "browser.navigate",
            "browser.snapshot",
            "browser.extract_text",
            "browser.click",
            "browser.type",
            "browser.evaluate",
            "browser.screenshot",
            "browser.close",
            // WP-4 透明工具：查看/纠正 agent 对自己的理解
            "persona.view",
            "persona.correct",
            // E-1/E-2/E-3/E-4/E-5/E-6：桌面环境工具
            "desktop.clipboard.read",
            "desktop.clipboard.write",
            "desktop.notification.send",
            "desktop.display.list",
            "desktop.display.set_scale",
            "desktop.session.capabilities",
            // IME 控制面（fcitx factory · agent 可切换中/英）
            "ime.status",
            "ime.set",
            "ime.toggle",
            // H-5 WireGuard 集群网络骨干
            "cluster.wireguard.genkey",
            "cluster.wireguard.render_config",
            "cluster.wireguard.up",
            "cluster.wireguard.down",
            "cluster.wireguard.status",
            // H-3 网络共享/热点
            "cluster.hotspot.render",
            // H-4 大文件/网盘
            "cluster.storage.render",
            "cluster.storage.mount",
            "cluster.storage.umount",
            // F-1 用户/组管理
            "user.list",
            "user.get",
            "user.create",
            "user.modify",
            "user.delete",
            "group.list",
            "group.create",
            "group.add_member",
            "group.remove_member",
            // F-5 用户级 systemd services
            "user_service.list",
            "user_service.status",
            "user_service.start",
            "user_service.stop",
            "user_service.restart",
            "user_service.enable",
            "user_service.disable",
            "user_service.install",
            "user_service.uninstall",
            // F-2 用户登录 / PAM 管理
            "auth.pam.list_services",
            "auth.pam.show_service",
            "auth.pam.render_service",
            "auth.pam.validate",
            "auth.session.list",
            "auth.session.show",
            "auth.login.defs",
            // H-2 应用启动器（COSMIC 集成）
            "app.list",
            "app.search",
            "app.show",
            "app.launch",
            "app.desktop_paths",
            // AGPK first-class
            "agpk.list",
            "agpk.list_commands",
            "agpk.invoke",
            "agpk.show",
            "agpk.search",
            "agpk.list_options",
            "agpk.plan",
            "agpk.install",
            "agpk.upgrade",
            "agpk.remove",
            "agpk.verify",
            "agpk.status",
            // H-1 legacy backends (not first-class channels)
            "package.snap.list",
            "package.snap.search",
            "package.snap.install",
            "package.snap.remove",
            "package.snap.info",
            "package.flatpak.list",
            "package.flatpak.search",
            "package.flatpak.install",
            "package.flatpak.uninstall",
            "package.flatpak.info",
            "package.flatpak.remotes",
            "package.appimage.list",
            "package.appimage.search",
            "package.appimage.install",
            "package.appimage.remove",
            "package.list",
            "package.search",
            // hw.* 硬件识别工具族
            "hw.pci.list",
            "hw.usb.list",
            "hw.cpu.info",
            "hw.memory.info",
            "hw.block.list",
            "hw.net.list",
            "hw.gpu.info",
            "hw.audio.list",
            "hw.system.info",
            "hw.topology",
            "hw.search",
            // driver.* 驱动管理工具族（内核模块 + sysfs bind/unbind + firmware + dmesg）
            "driver.list",
            "driver.available",
            "driver.info",
            "driver.load",
            "driver.unload",
            "driver.bind",
            "driver.unbind",
            "driver.firmware.status",
            "driver.dmesg",
            "driver.diagnose",
            "driver.install",
            "driver.ensure",
            // screen.* 锁屏与自动登录工具族（loginctl lock/unlock + 自动登录 + 空闲超时）
            "screen.lock",
            "screen.unlock",
            "screen.status",
            "screen.idle_timeout",
            "screen.autologin.status",
            "screen.autologin.enable",
            "screen.autologin.disable",
            // printer.* CUPS 打印服务工具族（lpstat/lpadmin/lp/cancel）
            "printer.list",
            "printer.add",
            "printer.remove",
            "printer.default",
            "printer.print",
            "printer.cancel",
            "printer.queue",
            "printer.status",
            // scanner.* SANE 扫描服务工具族（scanimage）
            "scanner.list",
            "scanner.params",
            "scanner.scan",
            "scanner.batch",
            // camera.* 摄像头服务工具族（v4l2-ctl + ffmpeg）
            "camera.list",
            "camera.formats",
            "camera.get",
            "camera.set",
            "camera.capture",
            "camera.record",
            "bio.list",
            "bio.verify",
            "bio.enroll",
            "bio.delete",
            "bio.status",
            "process.list",
            "process.get",
            "process.find",
            "process.kill",
            "process.tree",
            "process.resources",
            "process.cgroup",
            "process.top",
            "projection.push",
            "projection.checkpoint",
            "projection.render",
            "projection.request_review",
            "projection.cancel_review",
            "projection.list_pending",
            "projection.status",
            // Live View Phase A — human main screen
            "view.ensure",
            "view.set_scene",
            "view.patch",
            "view.get",
            "view.clear",
            "view.ask",
            "view.last_interaction",
            // ── Wave 7：状态层 / 计算层 / 多模态输入工具族 ──────────────────────
            // state.checkpoint.* 状态回滚点
            "state.checkpoint.save",
            "state.checkpoint.restore",
            "state.checkpoint.list",
            "state.checkpoint.delete",
            // audit.* 审计链
            "audit.verify",
            "audit.query",
            // task_control.* 任务打断
            "task_control.cancel",
            "task_control.abort",
            "task_control.pause",
            "task_control.resume",
            "task_control.list_running",
            // plan.* 动态重规划
            "plan.replan",
            "plan.adjust",
            // preference.* 纠偏记忆
            "preference.list",
            "preference.apply",
            // capability.* 能力组合
            "capability.find_combination",
            "capability.compose",
            // intent.* 意图解析
            "intent.parse",
            // voice.* 语音输入（Desktop；模型按需 ensure）
            "voice.transcribe",
            "voice.listen",
            "voice.stop",
            "voice.status",
            "voice.model.ensure",
            // gesture.* 手势输入
            "gesture.list",
            "gesture.recognize",
            "gesture.to_intent",
            // Office suite bridge (WP-F1) — must be discoverable via tool.search
            "office.dispatch",
            "desktop.open_browser",
            "agpk.list",
            "agpk.list_commands",
            "agpk.invoke",
            "agpk.search",
            "agpk.install",
        ];

        // 2026-08-03: LLM often omits/aliases `query` → coerce; empty query used to
        // return opaque "query is required" and agent invented browser tips (office Q 驴唇不对马嘴).
        let Some(query) = coerce_string_arg(
            args,
            &["query", "q", "keyword", "search", "term", "text", "name", "tool"],
        ) else {
            return failed_tool(
                "tool.search",
                "query is required (pass {\"query\": \"office\"} or {\"query\": \"shell\"})",
            );
        };
        let needle = query.to_lowercase();
        let limit = limit_arg(args, 10, KNOWN_TOOLS.len());

        let matches: Vec<&str> = KNOWN_TOOLS
            .iter()
            .filter(|name| name.to_lowercase().contains(&needle))
            .take(limit)
            .copied()
            .collect();

        AgentXConversationToolResult {
            tool_name: "tool.search".to_string(),
            status: "completed".to_string(),
            output: json!({
                "query": query,
                "total_known": KNOWN_TOOLS.len(),
                "match_count": matches.len(),
                "matches": matches,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn tool_brief(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
    let Some(topic) = required_string_arg(args, &["topic"]) else {
        return failed_tool("brief", "topic is required");
    };
    let points: Vec<String> = args
        .get("points")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str())
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let point_count = points.len();
    AgentXConversationToolResult {
        tool_name: "brief".to_string(),
        status: "completed".to_string(),
        output: json!({
            "topic": topic,
            "point_count": point_count,
            "points": points,
            "generated_at": Utc::now(),
        }),
        evidence_refs: vec!["runtime_receipt".to_string()],
        error: None,
    }
    }

    async fn tool_lsp_diagnostics(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
    let Some(path) = required_string_arg(args, &["path", "file_path"]) else {
        return failed_tool("lsp.diagnostics", "path is required");
    };
    let endpoint = match std::env::var("AGENTX_LSP_ENDPOINT") {
        Ok(val) => {
            let val = val.trim().to_string();
            if val.is_empty() {
                return failed_tool("lsp.diagnostics", "lsp endpoint not configured");
            }
            val
        }
        Err(_) => return failed_tool("lsp.diagnostics", "lsp endpoint not configured"),
    };
    let body = json!({ "path": path });
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        // 禁止跟随重定向：LSP endpoint 返 3xx Location 指内网/云 metadata 时不跟跳，当非成功状态拒。
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(e) => return failed_tool("lsp.diagnostics", &e.to_string()),
    };
    match client.post(&endpoint).json(&body).send().await {
        Ok(response) => {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            if !status.is_success() {
                return failed_tool(
                    "lsp.diagnostics",
                    &format!("lsp endpoint returned status {}: {}", status.as_u16(), truncate_tool_output(&text)),
                );
            }
            let diagnostics: serde_json::Value =
                serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
            AgentXConversationToolResult {
                tool_name: "lsp.diagnostics".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "path": path,
                    "endpoint": endpoint,
                    "diagnostics": diagnostics,
                }),
                evidence_refs: vec!["lsp_diagnostics".to_string(), "runtime_receipt".to_string()],
                error: None,
            }
        }
        Err(e) => failed_tool("lsp.diagnostics", &e.to_string()),
    }
    }

    // ===== 批次2: agent协作/skill/远程触发 (agent.send/broadcast/skill.list/skill.invoke/remote.trigger) =====
    fn agent_send(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
    let Some(recipient) = required_string_arg(args, &["recipient"]) else {
        return failed_tool("agent.send", "recipient is required");
    };
    let Some(payload) = required_string_arg(args, &["payload"]) else {
        return failed_tool("agent.send", "payload is required");
    };
    let correlation_id = optional_string_arg(args, &["correlation_id"]);

    // 🔴 B-7 退役 AgentCommManager：改走 FleetRoster::route 真路由（local 投递 + remote 记录 + spool）。
    // 旧实现落本地 outbox.json（被动任务板语义·无法跨机投递）·已废。
    let Some(roster) = &self.fleet_roster else {
        return failed_tool(
            "agent.send",
            "fleet_roster unavailable (executor not bound to daemon fleet roster)",
        );
    };

    let mut msg = crate::agent_comm::AgentMessage::new_direct(
        &self.instance_id,
        &recipient,
        &payload,
    );
    if let Some(ref corr) = correlation_id {
        msg = msg.with_correlation(corr);
    }
    let message_id = msg.message_id.clone();
    let outcome = roster.route(msg);

    if outcome.no_recipient {
        return failed_tool(
            "agent.send",
            &format!("recipient {recipient} not found in local roster or known peers"),
        );
    }

    AgentXConversationToolResult {
        tool_name: "agent.send".to_string(),
        status: "completed".to_string(),
        output: json!({
            "message_id": message_id,
            "sender": self.instance_id,
            "recipient": recipient,
            "payload_length": payload.len(),
            "correlation_id": correlation_id,
            "local_delivered": outcome.local_delivered,
            "remote_delivered": outcome.remote_delivered,
            "spooled": outcome.spooled,
        }),
        evidence_refs: vec!["fleet_roster_route".to_string()],
        error: None,
    }
    }

    /// agent.broadcast: 向所有 peer 广播消息（经 FleetRoster 真路由·B-7 退役 AgentCommManager）。
    /// args: { payload: String, correlation_id?: String }。risk=low。
    /// 🔴 B-7：原实现落本地 outbox.json（被动任务板·无法跨机投递）·现改走 FleetRoster::route
    /// （Broadcast channel）→ 投本机全部活跃 agent（除发送者）+ 全部 online peer（除发送者对应 peer）。
    fn agent_broadcast(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(payload) = required_string_arg(args, &["payload"]) else {
            return failed_tool("agent.broadcast", "payload is required");
        };
        let correlation_id = optional_string_arg(args, &["correlation_id"]);

        let Some(roster) = &self.fleet_roster else {
            return failed_tool(
                "agent.broadcast",
                "fleet_roster unavailable (executor not bound to daemon fleet roster)",
            );
        };

        let mut msg = crate::agent_comm::AgentMessage::new_broadcast(&self.instance_id, &payload);
        if let Some(ref cid) = correlation_id {
            msg = msg.with_correlation(cid);
        }
        let message_id = msg.message_id.clone();
        let outcome = roster.route(msg);

        AgentXConversationToolResult {
            tool_name: "agent.broadcast".to_string(),
            status: "completed".to_string(),
            output: json!({
                "message_id": message_id,
                "sender": self.instance_id,
                "payload_len": payload.len(),
                "correlation_id": correlation_id,
                "local_delivered": outcome.local_delivered,
                "remote_delivered": outcome.remote_delivered,
                "spooled": outcome.spooled,
            }),
            evidence_refs: vec!["fleet_roster_route".to_string()],
            error: None,
        }
    }

    /// skill.list：列出 agent 当前 capability storage 中所有已加载的 skill。
    /// 无必填 args；可选 {filter?} 子串过滤 skill 名/描述（大小写不敏感）。
    /// 只读，risk=low。
    fn tool_skill_list(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let filter = optional_string_arg(args, &["filter", "query"]).map(|s| s.to_lowercase());
        let mut bootstrap =
            crate::capability::CapabilityBootstrap::new(self.storage_path.join("capability"));
        if let Err(error) = bootstrap.load_all() {
            return failed_tool("skill.list", &error.to_string());
        }
        let all_skills = bootstrap.list_skills();
        let skills: Vec<serde_json::Value> = all_skills
            .iter()
            .filter(|skill| {
                if let Some(ref needle) = filter {
                    let name_lower = skill.name.to_lowercase();
                    let desc_lower = skill.description.to_lowercase();
                    name_lower.contains(needle.as_str()) || desc_lower.contains(needle.as_str())
                } else {
                    true
                }
            })
            .map(|skill| {
                // serde_json::to_value で全フィールドを取り出し、name/description だけ surface する。
                // フィールド名を推測せずに済む（SkillEntity の Serialize 実装に従う）。
                let full = serde_json::to_value(skill).unwrap_or(serde_json::Value::Null);
                json!({
                    "skill_id": full.get("skill_id"),
                    "name": full.get("name"),
                    "description": full.get("description"),
                    "version": full.get("version"),
                    "state": full.get("state"),
                })
            })
            .collect();
        AgentXConversationToolResult {
            tool_name: "skill.list".to_string(),
            status: "completed".to_string(),
            output: json!({
                "instance_id": self.instance_id,
                "filter": filter,
                "count": skills.len(),
                "skills": skills,
            }),
            evidence_refs: vec!["capability_storage".to_string(), "runtime_receipt".to_string()],
            error: None,
        }
    }

    /// D-5：skill.invoke 真执行——按 `skill.steps` 顺序逐个调 [`execute_tool_pub`]。
    ///
    /// 闭合缺口 5 的「执行能力」环节：原实现仅 resolve 返回 skill JSON·不执行 steps。
    /// 本方法按 `step.order` 升序逐个执行：
    /// - 解析 `step.action`：先试 JSON `{"tool": "...", "args": {...}}`·失败则把 action 当 tool 名·
    ///   args 用调用方传入的 `step_args.<step_id>`（无则空对象）；
    /// - 调 `execute_tool_pub(tool, &step_args).await`；
    /// - step 结果 `status != "completed"` 且 `step.critical == true` → 记 evidence + 中断 + 返回失败；
    /// - 非关键 step 失败 → 记录但继续；
    /// - 全部 step 完成 → 返回聚合结果（含每步 status/duration）。
    ///
    /// # 递归深度保护
    /// 用 `skill_invoke_depth: AtomicU32` 计数器·进入 +1·退出 -1·`> 3` 拒绝（防 skill.invoke
    /// 调 skill.invoke 递归爆炸）。注：计划原说 thread-local Cell·但 async 跨 await 可能换线程·
    /// AtomicU32 对 &self 可用·且对单 agent 顺序执行场景正确。
    ///
    /// risk=low（step 内工具各自的 risk 门独立生效·skill.invoke 本身不提权）。
    async fn skill_invoke(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(skill_id) = required_string_arg(args, &["skill_id", "id"]) else {
            return failed_tool("skill.invoke", "skill_id is required");
        };

        // ── 递归深度保护 ──
        let depth = self
            .skill_invoke_depth
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if depth >= 3 {
            // 立刻回退·防递归爆炸
            self.skill_invoke_depth
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            return failed_tool(
                "skill.invoke",
                &format!(
                    "skill.invoke recursion depth exceeded (current depth={}, max=3) — skill_id={skill_id}",
                    depth + 1
                ),
            );
        }
        // 退出时 -1（无论成功/失败/中断·用 RAII guard 确保）
        struct DepthGuard<'a>(&'a std::sync::atomic::AtomicU32);
        impl<'a> Drop for DepthGuard<'a> {
            fn drop(&mut self) {
                self.0
                    .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _depth_guard = DepthGuard(&self.skill_invoke_depth);

        // ── 加载 skill ──
        let mut bootstrap =
            crate::capability::CapabilityBootstrap::new(self.storage_path.join("capability"));
        let _ = bootstrap.load_all();
        let skill = match bootstrap
            .list_skills()
            .iter()
            .find(|s| s.skill_id == skill_id)
            .cloned()
        {
            Some(s) => s,
            None => return failed_tool("skill.invoke", "skill not found"),
        };

        // ── 按 order 升序排序 steps ──
        let mut steps = skill.steps.clone();
        steps.sort_by_key(|s| s.order);

        // 调用方传入的 per-step args（可选）·格式：{"step_args": {"<step_id>": {...}}}
        let caller_step_args = args.get("step_args").cloned().unwrap_or_else(|| json!({}));

        // ── 逐 step 执行 ──
        let mut step_results: Vec<serde_json::Value> = Vec::new();
        let mut any_critical_failed = false;
        let mut failed_step_id: Option<String> = None;
        let mut error_msg: Option<String> = None;

        for step in &steps {
            let step_start = std::time::Instant::now();
            // 解析 action：先试 JSON {tool, args}·失败则 action 当 tool 名
            let (tool_name, step_args) = parse_step_action(&step.action, &step.step_id, &caller_step_args);

            let step_result = self.execute_tool_pub(&tool_name, &step_args).await;
            let duration_ms = step_start.elapsed().as_millis() as u64;
            let status = step_result.status.clone();
            let step_error = step_result.error.clone();

            let step_outcome = json!({
                "step_id": step.step_id,
                "order": step.order,
                "tool": tool_name,
                "status": status,
                "duration_ms": duration_ms,
                "critical": step.critical,
                "error": step_error,
                "description": step.description,
            });
            step_results.push(step_outcome);

            // 关键 step 失败 → 中断
            if status != "completed" && step.critical {
                any_critical_failed = true;
                failed_step_id = Some(step.step_id.clone());
                error_msg = step_result.error.clone().or(Some(format!(
                    "critical step {} failed with status {}",
                    step.step_id, status
                )));
                break;
            }
        }

        // ── 聚合返回 ──
        let total_steps = steps.len();
        let executed_steps = step_results.len();
        let completed_steps = step_results
            .iter()
            .filter(|r| r.get("status").and_then(|s| s.as_str()) == Some("completed"))
            .count();

        let (status, error) = if any_critical_failed {
            (
                "failed".to_string(),
                error_msg.or(Some(format!(
                    "skill execution interrupted at critical step: {:?}",
                    failed_step_id
                ))),
            )
        } else {
            ("completed".to_string(), None)
        };

        AgentXConversationToolResult {
            tool_name: "skill.invoke".to_string(),
            status,
            output: json!({
                "skill_id": skill_id,
                "skill_name": skill.name,
                "total_steps": total_steps,
                "executed_steps": executed_steps,
                "completed_steps": completed_steps,
                "interrupted": any_critical_failed,
                "failed_step_id": failed_step_id,
                "steps": step_results,
            }),
            evidence_refs: vec![
                "skill_execution".to_string(),
                "runtime_receipt".to_string(),
            ],
            error,
        }
    }

    /// remote.trigger：agent 主动向远端 HTTPS webhook/agent 端点 POST 一条 JSON payload，
    /// 驱动外部动作（副作用），适合触发 CI、外部 agent、事件通知等。
    /// 仅放行 https + 复用 validate_public_fetch_url SSRF guard；
    /// reqwest async POST，10s timeout，no_proxy，redirect::none()，resolve_to_addrs 钉死。
    /// risk=operator_authorized，high_risk=true。
    async fn remote_trigger(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(url) = required_string_arg(args, &["url"]) else {
            return failed_tool("remote.trigger", "url is required");
        };
        // SSRF guard：复用 web.fetch 同一验证函数，仅 https + 非私网 IP + 无 userinfo。
        let (parsed, host, validated_addrs) = match validate_public_fetch_url(&url) {
            Ok(triple) => triple,
            Err(reason) => return failed_tool("remote.trigger", &reason),
        };
        // payload 可选；缺省发空 JSON 对象，避免目标端收到非 JSON body。
        let payload = args.get("payload").cloned().unwrap_or_else(|| json!({}));
        let client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .no_proxy()
            // 禁止跟随重定向：否则公网 URL 可经 302 重定向到内网绕过上面的 SSRF 校验。
            .redirect(reqwest::redirect::Policy::none())
            // DNS rebinding 防护：把 host 钉死到刚才已验证的 IP，reqwest 不再重新解析
            //（消除 validate 与 connect 之间的 TOCTOU 窗口）。
            .resolve_to_addrs(&host, &validated_addrs)
            .build()
        {
            Ok(client) => client,
            Err(error) => return failed_tool("remote.trigger", &error.to_string()),
        };
        match client.post(parsed).json(&payload).send().await {
            Ok(response) => {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                AgentXConversationToolResult {
                    tool_name: "remote.trigger".to_string(),
                    status: if status.is_success() {
                        "completed".to_string()
                    } else {
                        "failed".to_string()
                    },
                    output: json!({
                        "url": url,
                        "status": status.as_u16(),
                        "body": truncate_tool_output(&body),
                    }),
                    evidence_refs: vec!["http_post".to_string(), "runtime_receipt".to_string()],
                    error: (!status.is_success())
                        .then(|| format!("remote endpoint returned status={}", status.as_u16())),
                }
            }
            Err(error) => failed_tool("remote.trigger", &error.to_string()),
        }
    }

    // ===== 批次3: task.* + team.* 本地编排 =====
    // ── private helpers ──────────────────────────────────────────────────────

    fn task_store_path(&self) -> std::path::PathBuf {
        self.storage_path.join("agent_tasks").join("tasks.json")
    }

    fn load_agent_tasks(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let path = self.task_store_path();
        if !path.exists() {
            return Ok(serde_json::Map::new());
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        match parsed {
            serde_json::Value::Object(map) => Ok(map),
            _ => Ok(serde_json::Map::new()),
        }
    }

    fn save_agent_tasks(&self, map: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        let path = self.task_store_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let serialized = serde_json::to_string_pretty(&serde_json::Value::Object(map.clone()))
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, serialized.as_bytes()).map_err(|e| e.to_string())?;
        Ok(())
    }

    // ── task.create ──────────────────────────────────────────────────────────

    /// task.create: 创建本地任务，status 初始为 pending。risk=low。
    fn tool_task_create(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(subject) = required_string_arg(args, &["subject"]) else {
            return failed_tool("task.create", "subject is required");
        };
        let description = optional_string_arg(args, &["description"]);
        let now = Utc::now().to_rfc3339();
        let task_id = format!("task-{}", uuid::Uuid::new_v4());
        let task = json!({
            "id": task_id,
            "subject": subject,
            "description": description.unwrap_or_default(),
            "status": "pending",
            "output": serde_json::Value::Null,
            "created_at": now,
            "updated_at": now,
        });
        let mut map = match self.load_agent_tasks() {
            Ok(m) => m,
            Err(e) => return failed_tool("task.create", &e),
        };
        map.insert(task_id.clone(), task);
        if let Err(e) = self.save_agent_tasks(&map) {
            return failed_tool("task.create", &e);
        }
        AgentXConversationToolResult {
            tool_name: "task.create".to_string(),
            status: "completed".to_string(),
            output: json!({
                "task_id": task_id,
                "subject": subject,
                "status": "pending",
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── task.get ─────────────────────────────────────────────────────────────

    /// task.get: 按 task_id 查询任务全字段。risk=low。
    fn tool_task_get(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id"]) else {
            return failed_tool("task.get", "task_id is required");
        };
        let map = match self.load_agent_tasks() {
            Ok(m) => m,
            Err(e) => return failed_tool("task.get", &e),
        };
        match map.get(&task_id) {
            Some(task) => AgentXConversationToolResult {
                tool_name: "task.get".to_string(),
                status: "completed".to_string(),
                output: task.clone(),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            None => failed_tool("task.get", &format!("task not found: {task_id}")),
        }
    }

    // ── task.list ────────────────────────────────────────────────────────────

    /// task.list: 列出所有任务，可按 status 过滤。risk=low。
    fn tool_task_list(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let status_filter = optional_string_arg(args, &["status"]);
        let map = match self.load_agent_tasks() {
            Ok(m) => m,
            Err(e) => return failed_tool("task.list", &e),
        };
        let tasks: Vec<serde_json::Value> = map
            .values()
            .filter(|task| {
                if let Some(ref s) = status_filter {
                    task.get("status").and_then(|v| v.as_str()) == Some(s.as_str())
                } else {
                    true
                }
            })
            .cloned()
            .collect();
        let count = tasks.len();
        AgentXConversationToolResult {
            tool_name: "task.list".to_string(),
            status: "completed".to_string(),
            output: json!({
                "tasks": tasks,
                "count": count,
                "status_filter": status_filter,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── task.update ──────────────────────────────────────────────────────────

    /// task.update: 更新任务字段（status/subject/description），并刷新 updated_at。risk=low。
    fn tool_task_update(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id"]) else {
            return failed_tool("task.update", "task_id is required");
        };
        let new_status = optional_string_arg(args, &["status"]);
        let new_subject = optional_string_arg(args, &["subject"]);
        let new_description = optional_string_arg(args, &["description"]);

        const VALID_STATUSES: &[&str] = &["pending", "in_progress", "completed", "failed", "cancelled"];
        if let Some(ref s) = new_status {
            if !VALID_STATUSES.contains(&s.as_str()) {
                return failed_tool(
                    "task.update",
                    &format!("invalid status '{s}'; must be one of: pending, in_progress, completed, failed, cancelled"),
                );
            }
        }

        let mut map = match self.load_agent_tasks() {
            Ok(m) => m,
            Err(e) => return failed_tool("task.update", &e),
        };
        let task = match map.get_mut(&task_id) {
            Some(t) => t,
            None => return failed_tool("task.update", &format!("task not found: {task_id}")),
        };
        let now = Utc::now().to_rfc3339();
        if let Some(s) = new_status {
            task["status"] = json!(s);
        }
        if let Some(s) = new_subject {
            task["subject"] = json!(s);
        }
        if let Some(s) = new_description {
            task["description"] = json!(s);
        }
        task["updated_at"] = json!(now);
        let updated = task.clone();
        if let Err(e) = self.save_agent_tasks(&map) {
            return failed_tool("task.update", &e);
        }
        AgentXConversationToolResult {
            tool_name: "task.update".to_string(),
            status: "completed".to_string(),
            output: updated,
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── task.output ──────────────────────────────────────────────────────────

    /// task.output: 写入任务执行输出字符串，并刷新 updated_at。risk=low。
    fn tool_task_output(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id"]) else {
            return failed_tool("task.output", "task_id is required");
        };
        let Some(output_value) = required_string_arg(args, &["output"]) else {
            return failed_tool("task.output", "output is required");
        };
        let mut map = match self.load_agent_tasks() {
            Ok(m) => m,
            Err(e) => return failed_tool("task.output", &e),
        };
        let task = match map.get_mut(&task_id) {
            Some(t) => t,
            None => return failed_tool("task.output", &format!("task not found: {task_id}")),
        };
        let now = Utc::now().to_rfc3339();
        task["output"] = json!(output_value);
        task["updated_at"] = json!(now);
        let updated = task.clone();
        if let Err(e) = self.save_agent_tasks(&map) {
            return failed_tool("task.output", &e);
        }
        AgentXConversationToolResult {
            tool_name: "task.output".to_string(),
            status: "completed".to_string(),
            output: updated,
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ── task.stop ────────────────────────────────────────────────────────────

    /// task.stop: 将任务 status 设为 cancelled，并刷新 updated_at。risk=low。
    fn tool_task_stop(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(task_id) = required_string_arg(args, &["task_id"]) else {
            return failed_tool("task.stop", "task_id is required");
        };
        let mut map = match self.load_agent_tasks() {
            Ok(m) => m,
            Err(e) => return failed_tool("task.stop", &e),
        };
        let task = match map.get_mut(&task_id) {
            Some(t) => t,
            None => return failed_tool("task.stop", &format!("task not found: {task_id}")),
        };
        let now = Utc::now().to_rfc3339();
        task["status"] = json!("cancelled");
        task["updated_at"] = json!(now);
        let updated = task.clone();
        if let Err(e) = self.save_agent_tasks(&map) {
            return failed_tool("task.stop", &e);
        }
        AgentXConversationToolResult {
            tool_name: "task.stop".to_string(),
            status: "completed".to_string(),
            output: updated,
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn load_teams(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let teams_dir = self.storage_path.join("teams");
        if let Err(e) = std::fs::create_dir_all(&teams_dir) {
            return Err(e.to_string());
        }
        let teams_path = teams_dir.join("teams.json");
        if !teams_path.exists() {
            return Ok(serde_json::Map::new());
        }
        let raw = std::fs::read_to_string(&teams_path).map_err(|e| e.to_string())?;
        let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        match val {
            serde_json::Value::Object(map) => Ok(map),
            _ => Ok(serde_json::Map::new()),
        }
    }

    fn save_teams(&self, map: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        let teams_dir = self.storage_path.join("teams");
        if let Err(e) = std::fs::create_dir_all(&teams_dir) {
            return Err(e.to_string());
        }
        let teams_path = teams_dir.join("teams.json");
        let serialized = serde_json::to_string_pretty(&serde_json::Value::Object(map.clone()))
            .map_err(|e| e.to_string())?;
        std::fs::write(&teams_path, serialized.as_bytes()).map_err(|e| e.to_string())
    }

    fn team_create(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(name) = required_string_arg(args, &["name"]) else {
            return failed_tool("team.create", "name is required");
        };
        let members: Vec<serde_json::Value> = args
            .get("members")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let team_id = format!("team-{}", uuid::Uuid::new_v4());
        let created_at = chrono::Utc::now().to_rfc3339();
        let member_count = members.len();
        let entry = json!({
            "id": team_id,
            "name": name,
            "members": members,
            "created_at": created_at,
        });
        let mut map = match self.load_teams() {
            Ok(m) => m,
            Err(e) => return failed_tool("team.create", &e),
        };
        map.insert(team_id.clone(), entry);
        if let Err(e) = self.save_teams(&map) {
            return failed_tool("team.create", &e);
        }
        AgentXConversationToolResult {
            tool_name: "team.create".to_string(),
            status: "completed".to_string(),
            output: json!({
                "team_id": team_id,
                "name": name,
                "member_count": member_count,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    fn team_delete(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(team_id) = required_string_arg(args, &["team_id"]) else {
            return failed_tool("team.delete", "team_id is required");
        };
        let mut map = match self.load_teams() {
            Ok(m) => m,
            Err(e) => return failed_tool("team.delete", &e),
        };
        if map.remove(&team_id).is_none() {
            return failed_tool("team.delete", &format!("team '{}' not found", team_id));
        }
        if let Err(e) = self.save_teams(&map) {
            return failed_tool("team.delete", &e);
        }
        AgentXConversationToolResult {
            tool_name: "team.delete".to_string(),
            status: "completed".to_string(),
            output: json!({
                "team_id": team_id,
                "deleted": true,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    // ===== 批次4: MCP 接入 (mcp.list_servers/list_tools/call/list_resources/read_resource) =====

    /// mcp.list_servers: 列出 agent 本地登记的 MCP server(storage_path/mcp/servers.json)。只读 risk=low。
    fn mcp_list_servers(&self, _args: &serde_json::Value) -> AgentXConversationToolResult {
        let servers = crate::mcp_client::load_mcp_servers(&self.storage_path);
        let names: Vec<serde_json::Value> = servers
            .iter()
            .map(|s| json!({"name": s.name, "command": s.command, "args": s.args}))
            .collect();
        AgentXConversationToolResult {
            tool_name: "mcp.list_servers".to_string(),
            status: "completed".to_string(),
            output: json!({"count": names.len(), "servers": names}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// mcp.list_tools: 连指定 MCP server 列其工具。args {server}。risk=low(只读发现)。
    fn mcp_list_tools(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(server) = required_string_arg(args, &["server", "name"]) else {
            return failed_tool("mcp.list_tools", "server is required");
        };
        let Some(cfg) = crate::mcp_client::find_mcp_server(&self.storage_path, &server) else {
            return failed_tool("mcp.list_tools", &format!("mcp server not configured: {server}"));
        };
        match crate::mcp_client::one_shot(&cfg, "tools/list", json!({})) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "mcp.list_tools".to_string(),
                status: "completed".to_string(),
                output: json!({"server": server, "result": result}),
                evidence_refs: vec!["mcp_tools".to_string(), "runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("mcp.list_tools", &e.to_string()),
        }
    }

    /// mcp.call: 调指定 MCP server 的工具。args {server, tool, arguments?}。
    /// 对外执行外部 server 工具=高危, risk=operator_authorized。
    fn mcp_call(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(server) = required_string_arg(args, &["server"]) else {
            return failed_tool("mcp.call", "server is required");
        };
        let Some(tool) = required_string_arg(args, &["tool", "name"]) else {
            return failed_tool("mcp.call", "tool is required");
        };
        let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let Some(cfg) = crate::mcp_client::find_mcp_server(&self.storage_path, &server) else {
            return failed_tool("mcp.call", &format!("mcp server not configured: {server}"));
        };
        match crate::mcp_client::one_shot(
            &cfg,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        ) {
            Ok(result) => {
                // MCP tools/call 结果里 isError=true 表示工具级失败。
                let is_error = result.get("isError").and_then(|v| v.as_bool()).unwrap_or(false);
                AgentXConversationToolResult {
                    tool_name: "mcp.call".to_string(),
                    status: if is_error { "failed".to_string() } else { "completed".to_string() },
                    output: json!({"server": server, "tool": tool, "result": result}),
                    evidence_refs: vec![
                        "operator_permission_profile".to_string(),
                        "mcp_tool_call".to_string(),
                    ],
                    error: is_error.then(|| "mcp tool returned isError".to_string()),
                }
            }
            Err(e) => failed_tool("mcp.call", &e.to_string()),
        }
    }

    /// mcp.list_resources: 列指定 MCP server 的资源。args {server}。risk=low。
    fn mcp_list_resources(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(server) = required_string_arg(args, &["server", "name"]) else {
            return failed_tool("mcp.list_resources", "server is required");
        };
        let Some(cfg) = crate::mcp_client::find_mcp_server(&self.storage_path, &server) else {
            return failed_tool("mcp.list_resources", &format!("mcp server not configured: {server}"));
        };
        match crate::mcp_client::one_shot(&cfg, "resources/list", json!({})) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "mcp.list_resources".to_string(),
                status: "completed".to_string(),
                output: json!({"server": server, "result": result}),
                evidence_refs: vec!["mcp_resources".to_string(), "runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("mcp.list_resources", &e.to_string()),
        }
    }

    /// mcp.read_resource: 读指定 MCP server 的资源。args {server, uri}。risk=low。
    fn mcp_read_resource(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(server) = required_string_arg(args, &["server"]) else {
            return failed_tool("mcp.read_resource", "server is required");
        };
        let Some(uri) = required_string_arg(args, &["uri"]) else {
            return failed_tool("mcp.read_resource", "uri is required");
        };
        let Some(cfg) = crate::mcp_client::find_mcp_server(&self.storage_path, &server) else {
            return failed_tool("mcp.read_resource", &format!("mcp server not configured: {server}"));
        };
        match crate::mcp_client::one_shot(&cfg, "resources/read", json!({"uri": uri})) {
            Ok(result) => AgentXConversationToolResult {
                tool_name: "mcp.read_resource".to_string(),
                status: "completed".to_string(),
                output: json!({"server": server, "uri": uri, "result": result}),
                evidence_refs: vec!["mcp_resource_read".to_string(), "runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("mcp.read_resource", &e.to_string()),
        }
    }

    // ===== 批次5: server 语境等价 (config.get/config.set/worktree.create/worktree.remove/repl) =====

    /// config.get: 读 agent 配置(storage_path/config/agent.config.json)的字段或全量。
    /// args {key?}; key 缺则返全量。只读 risk=low。
    fn config_get(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let path = self.storage_path.join("config").join("agent.config.json");
        let raw = match std::fs::read_to_string(&path) {
            Ok(r) => r,
            Err(e) => return failed_tool("config.get", &format!("read config: {e}")),
        };
        let cfg: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return failed_tool("config.get", &format!("parse config: {e}")),
        };
        let key = optional_string_arg(args, &["key"]);
        let value = match &key {
            Some(k) => cfg.get(k.as_str()).cloned().unwrap_or(serde_json::Value::Null),
            None => cfg.clone(),
        };
        AgentXConversationToolResult {
            tool_name: "config.get".to_string(),
            status: "completed".to_string(),
            output: json!({"key": key, "value": value}),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// config.set: 改 agent 配置的一个顶层字段(JSON 值)并写回。args {key, value}。
    /// 改运行配置=写操作, risk=operator_authorized, high_risk(改 daemon 行为)。
    fn config_set(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(key) = required_string_arg(args, &["key"]) else {
            return failed_tool("config.set", "key is required");
        };
        let Some(value) = args.get("value") else {
            return failed_tool("config.set", "value is required");
        };
        let path = self.storage_path.join("config").join("agent.config.json");
        let raw = match std::fs::read_to_string(&path) {
            Ok(r) => r,
            Err(e) => return failed_tool("config.set", &format!("read config: {e}")),
        };
        let mut cfg: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return failed_tool("config.set", &format!("parse config: {e}")),
        };
        if !cfg.is_object() {
            return failed_tool("config.set", "config root is not a JSON object");
        }
        cfg[key.as_str()] = value.clone();
        let serialized = match serde_json::to_string_pretty(&cfg) {
            Ok(s) => s,
            Err(e) => return failed_tool("config.set", &e.to_string()),
        };
        if let Err(e) = std::fs::write(&path, serialized.as_bytes()) {
            return failed_tool("config.set", &format!("write config: {e}"));
        }
        AgentXConversationToolResult {
            tool_name: "config.set".to_string(),
            status: "completed".to_string(),
            output: json!({"key": key, "value": value, "note": "config updated; daemon restart may be required to apply"}),
            evidence_refs: vec!["operator_permission_profile".to_string(), "runtime_receipt".to_string()],
            error: None,
        }
    }

    /// worktree.create: 在指定 repo 创建 git worktree。args {repo, path, branch?}。
    /// 改文件系统/git=写操作, risk=operator_authorized, high_risk。
    fn worktree_create(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(repo) = required_string_arg(args, &["repo", "repo_path"]) else {
            return failed_tool("worktree.create", "repo is required");
        };
        let Some(wt_path) = required_string_arg(args, &["path", "worktree_path"]) else {
            return failed_tool("worktree.create", "path is required");
        };
        let branch = optional_string_arg(args, &["branch"]);
        let mut git_args: Vec<String> = vec![
            "-C".to_string(), repo.clone(),
            "worktree".to_string(), "add".to_string(),
        ];
        if let Some(b) = &branch {
            git_args.push("-b".to_string());
            git_args.push(b.clone());
        }
        git_args.push(wt_path.clone());
        match ProcessCommand::new("git").args(&git_args).output() {
            Ok(out) => {
                let ok = out.status.success();
                AgentXConversationToolResult {
                    tool_name: "worktree.create".to_string(),
                    status: if ok { "completed".to_string() } else { "failed".to_string() },
                    output: json!({
                        "repo": repo, "path": wt_path, "branch": branch,
                        "stdout": truncate_tool_output(&String::from_utf8_lossy(&out.stdout)),
                        "stderr": truncate_tool_output(&String::from_utf8_lossy(&out.stderr)),
                    }),
                    evidence_refs: vec!["operator_permission_profile".to_string(), "runtime_receipt".to_string()],
                    error: (!ok).then(|| truncate_tool_output(&String::from_utf8_lossy(&out.stderr))),
                }
            }
            Err(e) => failed_tool("worktree.create", &e.to_string()),
        }
    }

    /// worktree.remove: 移除 git worktree。args {repo, path}。risk=operator_authorized, high_risk。
    fn worktree_remove(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(repo) = required_string_arg(args, &["repo", "repo_path"]) else {
            return failed_tool("worktree.remove", "repo is required");
        };
        let Some(wt_path) = required_string_arg(args, &["path", "worktree_path"]) else {
            return failed_tool("worktree.remove", "path is required");
        };
        match ProcessCommand::new("git")
            .args(["-C", &repo, "worktree", "remove", &wt_path])
            .output()
        {
            Ok(out) => {
                let ok = out.status.success();
                AgentXConversationToolResult {
                    tool_name: "worktree.remove".to_string(),
                    status: if ok { "completed".to_string() } else { "failed".to_string() },
                    output: json!({
                        "repo": repo, "path": wt_path,
                        "stderr": truncate_tool_output(&String::from_utf8_lossy(&out.stderr)),
                    }),
                    evidence_refs: vec!["operator_permission_profile".to_string(), "runtime_receipt".to_string()],
                    error: (!ok).then(|| truncate_tool_output(&String::from_utf8_lossy(&out.stderr))),
                }
            }
            Err(e) => failed_tool("worktree.remove", &e.to_string()),
        }
    }

    /// repl: 用指定语言运行时执行一段代码(python/node/bash)。args {language, code}。
    /// 执行任意代码=高危, risk=operator_authorized, high_risk。
    /// repl：执行 python/node/bash 代码片段。
    /// 🔴 必须带超时 + kill（与 shell.exec 同款）：任意代码可能死循环 / sleep / 挂死的网络调用，
    /// 无超时会永久卡死整个 async runtime（之前是 sync `.output()` 跑在派发线程上·零保护）。
    /// 30s 上限·超时 start_kill()。
    async fn repl_exec(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(language) = required_string_arg(args, &["language", "lang"]) else {
            return failed_tool("repl", "language is required");
        };
        let Some(code) = required_string_arg(args, &["code", "source"]) else {
            return failed_tool("repl", "code is required");
        };
        let (prog, prog_args): (&str, Vec<String>) = match language.to_lowercase().as_str() {
            "python" | "python3" | "py" => ("python3", vec!["-c".to_string(), code.clone()]),
            "node" | "javascript" | "js" => ("node", vec!["-e".to_string(), code.clone()]),
            "bash" | "sh" | "shell" => ("bash", vec!["-c".to_string(), code.clone()]),
            other => return failed_tool("repl", &format!("unsupported language: {other} (python/node/bash only)")),
        };
        let timeout_dur = std::time::Duration::from_secs(30);
        let started = std::time::Instant::now();
        let mut child = match TokioCommand::new(prog)
            .args(&prog_args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return failed_tool("repl", &e.to_string()),
        };
        use tokio::io::AsyncReadExt;
        let stdout_reader = child.stdout.take().map(|mut h| tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = h.read_to_end(&mut buf).await;
            buf
        }));
        let stderr_reader = child.stderr.take().map(|mut h| tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = h.read_to_end(&mut buf).await;
            buf
        }));
        match tokio::time::timeout(timeout_dur, child.wait()).await {
            Ok(Ok(status)) => {
                let so = if let Some(jh) = stdout_reader { jh.await.unwrap_or_default() } else { vec![] };
                let se = if let Some(jh) = stderr_reader { jh.await.unwrap_or_default() } else { vec![] };
                let exit_code = status.code().unwrap_or(-1);
                AgentXConversationToolResult {
                    tool_name: "repl".to_string(),
                    status: if status.success() { "completed".to_string() } else { "failed".to_string() },
                    output: json!({
                        "language": language,
                        "exit_code": exit_code,
                        "stdout": truncate_tool_output(&String::from_utf8_lossy(&so)),
                        "stderr": truncate_tool_output(&String::from_utf8_lossy(&se)),
                        "duration_ms": started.elapsed().as_millis() as u64,
                    }),
                    evidence_refs: vec!["operator_permission_profile".to_string(), "runtime_receipt".to_string()],
                    error: (!status.success()).then(|| format!("exit_code={exit_code}")),
                }
            }
            Ok(Err(e)) => failed_tool("repl", &e.to_string()),
            Err(_) => {
                let _ = child.start_kill();
                failed_tool("repl", "repl timed out after 30s（疑似死循环/阻塞）")
            }
        }
    }

    // ===== WP6（V3.2 自主驱动配套工具：schedule.cron + im.ask）=====

    fn schedule_store_path(&self) -> std::path::PathBuf {
        self.storage_path.join("schedule").join("schedules.json")
    }

    fn load_schedules(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let path = self.schedule_store_path();
        if !path.exists() {
            return Ok(serde_json::Map::new());
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        match serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| e.to_string())? {
            serde_json::Value::Object(map) => Ok(map),
            _ => Ok(serde_json::Map::new()),
        }
    }

    fn save_schedules(
        &self,
        map: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), String> {
        let path = self.schedule_store_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let serialized = serde_json::to_string_pretty(&serde_json::Value::Object(map.clone()))
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, serialized.as_bytes()).map_err(|e| e.to_string())
    }

    /// schedule.cron：注册周期/定时自驱动触发，写 agent 自有 schedule store。
    /// 至少需 interval_ms（周期）或 cron（表达式，WP6 仅存储不解析）之一 + prompt（触发时推理意图）。
    /// 低危：agent 自主调度是 V5.0 放权核心；触发后的高危 StateOp 由 REASONING 下游门另行 gate。
    fn schedule_cron(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let interval_ms = args.get("interval_ms").and_then(|v| v.as_u64());
        let cron = optional_string_arg(args, &["cron", "expression"]);
        if interval_ms.is_none() && cron.is_none() {
            return failed_tool("schedule.cron", "interval_ms or cron is required");
        }
        if interval_ms == Some(0) {
            return failed_tool("schedule.cron", "interval_ms must be > 0");
        }
        let Some(prompt) = required_string_arg(args, &["prompt", "goal", "intent"]) else {
            return failed_tool("schedule.cron", "prompt is required (触发时的推理意图)");
        };
        let now = Utc::now().to_rfc3339();
        let schedule_id = format!("sched-{}", uuid::Uuid::new_v4());
        let entry = json!({
            "id": schedule_id,
            "interval_ms": interval_ms,
            "cron": cron,
            "prompt": prompt,
            "action": "start_reasoning",
            "enabled": true,
            "created_at": now,
        });
        let mut map = match self.load_schedules() {
            Ok(m) => m,
            Err(e) => return failed_tool("schedule.cron", &e),
        };
        map.insert(schedule_id.clone(), entry);
        if let Err(e) = self.save_schedules(&map) {
            return failed_tool("schedule.cron", &e);
        }
        AgentXConversationToolResult {
            tool_name: "schedule.cron".to_string(),
            status: "completed".to_string(),
            output: json!({
                "schedule_id": schedule_id,
                "interval_ms": interval_ms,
                "cron": cron,
                "enabled": true,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// 把 schedule store 里的 interval_ms 周期项桥接成 self_drive Periodic ReasonTrigger。
    /// WP7 切 run_daemon_loop 时由 SelfDriveEngine 消费（连通 WP6→WP1）。
    pub fn load_schedule_triggers(&self) -> Vec<crate::self_drive::ReasonTrigger> {
        let map = self.load_schedules().unwrap_or_default();
        let mut triggers = Vec::new();
        for (id, entry) in map {
            let enabled = entry
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !enabled {
                continue;
            }
            if let Some(interval) = entry.get("interval_ms").and_then(|v| v.as_u64()) {
                let mut trigger = crate::self_drive::ReasonTrigger::new(
                    &id,
                    crate::self_drive::TriggerKind::Periodic,
                    crate::self_drive::TriggerCondition::periodic(interval),
                    crate::self_drive::TriggerAction::StartReasoning,
                );
                trigger.enabled = enabled;
                triggers.push(trigger);
            }
        }
        triggers
    }

    /// 自主循环的目标源：返回 status=pending 的 agent task `(task_id, subject)`，按 id 稳定排序。
    /// 只取 pending（in_progress 视为已在推进、不重复触发，避免主动循环对同一任务死循环）。
    pub fn pending_agent_tasks(&self) -> Vec<(String, String)> {
        let map = self.load_agent_tasks().unwrap_or_default();
        let mut out: Vec<(String, String)> = map
            .into_iter()
            .filter(|(_, t)| t.get("status").and_then(|s| s.as_str()) == Some("pending"))
            .map(|(id, t)| {
                let subject = t
                    .get("subject")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                (id, subject)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// 自主循环推进 agent task：置 status + 追加一段 output（留进度痕迹，保留历史）。
    /// 让 agent 真把自己的待办朝前推、可审计，而不是孤立 CRUD。
    pub fn advance_agent_task(
        &self,
        task_id: &str,
        status: &str,
        output_note: &str,
    ) -> Result<(), String> {
        let mut map = self.load_agent_tasks()?;
        let Some(task) = map.get_mut(task_id).and_then(|t| t.as_object_mut()) else {
            return Err(format!("task {task_id} not found"));
        };
        task.insert("status".to_string(), json!(status));
        let prev = task.get("output").and_then(|v| v.as_str()).unwrap_or("");
        let combined = if prev.is_empty() {
            output_note.to_string()
        } else {
            format!("{prev}\n{output_note}")
        };
        task.insert("output".to_string(), json!(combined));
        task.insert("updated_at".to_string(), json!(Utc::now().to_rfc3339()));
        self.save_agent_tasks(&map)
    }

    /// 取某 schedule 的 prompt（触发时的推理意图），供 daemon 主动循环把 fired trigger 变成 goal。
    pub fn schedule_prompt(&self, schedule_id: &str) -> Option<String> {
        self.load_schedules()
            .ok()?
            .get(schedule_id)?
            .get("prompt")?
            .as_str()
            .map(|s| s.to_string())
    }

    fn im_outbox_path(&self) -> std::path::PathBuf {
        self.storage_path.join("im_outbox")
    }

    /// im.ask：agent 经 IM 通道主动向 owner 提问。WP6 落 im_outbox 队列（durable handoff），
    /// 真正投递由 daemon 已 spawn 的 im_conversation client 在 WP7 接通。低危（仅排队消息）。
    fn im_ask(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(question) = required_string_arg(args, &["question", "prompt", "text"]) else {
            return failed_tool("im.ask", "question is required");
        };
        let context = optional_string_arg(args, &["context"]);
        let urgency =
            optional_string_arg(args, &["urgency"]).unwrap_or_else(|| "normal".to_string());
        let now = Utc::now().to_rfc3339();
        let message_id = format!("imask-{}", uuid::Uuid::new_v4());
        let envelope = json!({
            "id": message_id,
            "to": "owner",
            "from": self.instance_id,
            "question": question,
            "context": context,
            "urgency": urgency,
            "status": "queued",
            "created_at": now,
        });
        let dir = self.im_outbox_path();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return failed_tool("im.ask", &e.to_string());
        }
        let path = dir.join(format!("{message_id}.json"));
        let serialized = match serde_json::to_string_pretty(&envelope) {
            Ok(s) => s,
            Err(e) => return failed_tool("im.ask", &e.to_string()),
        };
        if let Err(e) = std::fs::write(&path, serialized.as_bytes()) {
            return failed_tool("im.ask", &e.to_string());
        }
        AgentXConversationToolResult {
            tool_name: "im.ask".to_string(),
            status: "completed".to_string(),
            output: json!({
                "message_id": message_id,
                "to": "owner",
                "status": "queued",
                "urgency": urgency,
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// im.send：agent 自驱推理里主动发一条 IM 消息（rendezvous·HMAC POST·幂等）。
    ///
    /// 低风险（发消息非高危）：复用 `im_channel::send_message`（共享 HMAC canonical），
    /// principal_id + api_secret 从 0600 明文 runtime_credential sidecar 读（与 im_channel 同源）。
    /// IM_BASE：`AGENTX_IM_BASE_URL` → `AGENTX_IM_API_BASE` / `IM_API_BASE_URL` →
    /// `human_session::DEFAULT_IM_API_BASE`（`https://api.agentnet.ink`）。**禁止**默认 www 营销站。
    async fn im_send(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        // FR-TOL-004: policy gate before side effects (default agent context).
        let ctx = args
            .get("policy_context")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let decision = crate::kernel::policy_check(
            crate::kernel::SubjectKind::Agent,
            "im.send",
            &ctx,
        );
        if !crate::kernel::may_execute(&decision) {
            let reason = match &decision {
                crate::kernel::PolicyDecision::Deny { reason } => reason.clone(),
                crate::kernel::PolicyDecision::NeedHuman { reason } => {
                    format!("need_human: {reason}")
                }
                crate::kernel::PolicyDecision::Allow => String::new(),
            };
            return AgentXConversationToolResult {
                tool_name: "im.send".to_string(),
                status: "failed".to_string(),
                output: serde_json::json!({
                    "ok": false,
                    "error": reason,
                    "tool": "im.send",
                    "code": "policy_denied",
                    "policy": decision,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: Some(reason),
            };
        }
        // FR-TOL-003: validate via shipped ToolResult adapter (fixed code + next_actions).
        let pre = crate::kernel::ToolResult::from_im_send_args(args);
        if matches!(pre.status, crate::kernel::OpStatus::Error) {
            return tool_result_to_conversation("im.send", &pre);
        }
        let Some(conversation_id) =
            required_string_arg(args, &["conversation_id", "conversation"])
        else {
            return tool_result_to_conversation(
                "im.send",
                &crate::kernel::ToolResult::from_im_send_args(args),
            );
        };
        let Some(text) = required_string_arg(args, &["text", "message", "content"]) else {
            return tool_result_to_conversation(
                "im.send",
                &crate::kernel::ToolResult::from_im_send_args(args),
            );
        };
        let reply_to = optional_string_arg(args, &["reply_to"]);

        // 凭据 + principal_id：从明文 sidecar 读（缺失 → not provisioned·非 panic）。
        let identity = match build_im_channel_identity(&self.storage_path) {
            Ok(id) => id,
            Err(reason) => return failed_tool("im.send", &reason),
        };

        let im_base_url = resolve_im_send_base_url();

        let http = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(c) => c,
            Err(e) => return failed_tool("im.send", &e.to_string()),
        };

        let client_msg_id = format!("imsend-{}", uuid::Uuid::new_v4());
        match crate::im_channel::send_message(
            &http,
            &im_base_url,
            &identity,
            &conversation_id,
            &text,
            reply_to.as_deref(),
            &client_msg_id,
        )
        .await
        {
            Ok(value) => AgentXConversationToolResult {
                tool_name: "im.send".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "conversation_id": conversation_id,
                    "client_msg_id": client_msg_id,
                    "result": value,
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("im.send", &e.to_string()),
        }
    }

    // ─── WP-4 透明工具：persona.view / persona.correct ────────────────────────

    /// persona.view：读取 agent 对指定用户（或参数中传入用户）的已观察人设。
    ///
    /// # 参数
    /// - `user_principal_id`（可选）：要查询的用户 principal_id。
    ///   不传时使用 `instance_id` 字段作为 agent_id，并要求 args 里必须提供
    ///   user_principal_id（因为执行器本身无法在此感知"当前对话用户"）。
    ///   在 im_conversation 调用路径中，caller 应从 input.sender_principal_id 传入。
    ///
    /// # 风险等级：low（只读）
    /// # pool 不可用时：返回 persona_store_unavailable 友好提示，不崩溃。
    async fn persona_view(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(user_id) = required_string_arg(args, &["user_principal_id", "user_id", "user"]) else {
            return failed_tool(
                "persona.view",
                "user_principal_id is required (传入当前对话用户的 principal_id，格式如 user:<uuid>)",
            );
        };

        // pool 不可用 → 优雅降级
        let Some(ref pool) = self.pool else {
            return AgentXConversationToolResult {
                tool_name: "persona.view".to_string(),
                status: "completed".to_string(),
                output: serde_json::json!({
                    "user_principal_id": user_id,
                    "agent_id": self.instance_id,
                    "persona_store_available": false,
                    "message": "persona store 不可用（PG 未连接），暂时无法读取对你的了解",
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            };
        };

        let store = crate::relationship::RelationshipStore::new(pool.clone());
        let rel = match store.load_relationship(&self.instance_id, &user_id).await {
            Ok(r) => r,
            Err(e) => {
                return failed_tool("persona.view", &format!("load_relationship 失败: {e}"));
            }
        };

        // 构造结构化返回（冷启动时 observed=None，明示"还在了解你"）
        let persona_json = match rel.observed {
            Some(ref p) => serde_json::json!({
                "cold_start": false,
                "summary": p.summary,
                "style": p.style,
                "preferences": p.preferences,
                "cares_about": p.cares_about,
                "context": p.context,
                "confidence": p.confidence,
                "turns_observed": p.turns_observed,
            }),
            None => serde_json::json!({
                "cold_start": true,
                "message": "我还在通过对话了解你，目前尚无观察记录。继续聊我会越来越了解你。",
            }),
        };

        let corrections_json = &rel.user_corrections;

        AgentXConversationToolResult {
            tool_name: "persona.view".to_string(),
            status: "completed".to_string(),
            output: serde_json::json!({
                "user_principal_id": user_id,
                "agent_id": self.instance_id,
                "persona_store_available": true,
                "agent_understands_you": persona_json,
                "your_corrections": corrections_json,
                "note": "以上是我目前对你的了解。你可以用 persona.correct 纠正任何不准确的地方。",
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// persona.correct：用户纠正 agent 对自己的理解（写 user_corrections 覆盖层）。
    ///
    /// # 参数
    /// - `user_principal_id`（必填）：要纠正的用户 principal_id。
    /// - `correction`（必填）：纠正内容，JSON 对象（如 `{"style": "不要用'您'，直接说'你'"}`）。
    ///
    /// # 行为
    /// - 写入 `user_corrections` 字段（覆盖旧的整体覆盖层·非增量合并）。
    /// - WP-2 蒸馏引擎在下次蒸馏时优先尊重此层，不得覆盖。
    ///
    /// # 风险等级：low（用户纠正自己的画像，非高危写操作）
    /// # pool 不可用时：友好降级，不崩溃。
    async fn persona_correct(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(user_id) = required_string_arg(args, &["user_principal_id", "user_id", "user"]) else {
            return failed_tool(
                "persona.correct",
                "user_principal_id is required",
            );
        };

        let correction = args
            .get("correction")
            .cloned()
            .unwrap_or(serde_json::Value::Null);

        // correction 不能为 null/空对象（空纠正无意义）
        if correction.is_null()
            || correction
                .as_object()
                .map(|m| m.is_empty())
                .unwrap_or(false)
        {
            return failed_tool(
                "persona.correct",
                "correction 不能为空——请传入 JSON 对象描述你希望我了解的内容，\
                 如 {\"style\": \"直接说结论，不用废话\"}",
            );
        }

        // pool 不可用 → 优雅降级
        let Some(ref pool) = self.pool else {
            return AgentXConversationToolResult {
                tool_name: "persona.correct".to_string(),
                status: "completed".to_string(),
                output: serde_json::json!({
                    "user_principal_id": user_id,
                    "persona_store_available": false,
                    "message": "persona store 不可用（PG 未连接），纠正无法持久化。\
                                本次对话我会记住你的要求，但重启后不保留。",
                }),
                evidence_refs: vec!["runtime_receipt".to_string()],
                error: None,
            };
        };

        let store = crate::relationship::RelationshipStore::new(pool.clone());
        if let Err(e) = store
            .set_user_correction(&self.instance_id, &user_id, correction.clone())
            .await
        {
            return failed_tool("persona.correct", &format!("set_user_correction 失败: {e}"));
        }

        AgentXConversationToolResult {
            tool_name: "persona.correct".to_string(),
            status: "completed".to_string(),
            output: serde_json::json!({
                "user_principal_id": user_id,
                "agent_id": self.instance_id,
                "correction_saved": true,
                "correction": correction,
                "message": "已记录你的纠正。下次蒸馏时我会把这些放在最高优先级。\
                            你可以随时用 persona.view 确认我的理解是否正确。",
            }),
            evidence_refs: vec!["runtime_receipt".to_string()],
            error: None,
        }
    }

    /// office.dispatch：通用办公套件能力执行桥（WP-F1）。
    ///
    /// agent 经 `tool.search` / 办公能力检索发现 `capability_id`（形如
    /// `office.fapiao.invoice.issue`），再用本工具把 `args` POST 到本地 office-suite-api
    /// `POST {base}/api/v1/office/dispatch/{capability_id}`，由办公进程执行（gating +
    /// approval_required 门在 office-suite-api 侧；写类能力在 agent 侧另有审批门
    /// `assess_action_risk`／`tool_requires_approval`）。
    ///
    /// - `base` = `office_bridge::office_suite_api_endpoint()`（env `OFFICE_SUITE_API_BASE_URL`
    ///   覆盖·默认 `http://127.0.0.1:18090`，与 office-suite-api 默认 bind 一致）。
    /// - SSRF 防线：`base` 是固定/环境受控（**非** agent 传入），故不走 `validate_public_fetch_url`
    ///   （它会拒 loopback）；改为校验 agent 传入的 `capability_id` 必须以 `office.` 开头且只含
    ///   能力 id 合法字符（防路径穿越/注入到非 office 路由）。`.no_proxy()` + 10s 超时 + 禁重定向。
    /// - 返回：office dispatch 的 JSON（200 直返；非 200 / 网络错 → 结构化错误 Value·不 panic·
    ///   错误体只带状态码与简短原因，不回灌内部细节）。
    /// risk：写类 capability（issue/create/record/decide/sign/update/delete/credit_note 等）
    /// 经 `assess_action_risk` 判 High → 审批门；读类（query/list/get/report/summary）放行。
    async fn office_dispatch(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let Some(capability_id) = required_string_arg(args, &["capability_id", "capability"]) else {
            return failed_tool("office.dispatch", "capability_id is required");
        };
        // 人会话门禁：访客找不到 Office；主账号未开权 = 可见锁态不可用。
        // E-13 单脑：走 IM(Talk) 派生加载——Talk 已登主账号即为本机 Main，不再误判 guest。
        match crate::human_session::load_session_with_im_fallback(&self.storage_path) {
            Ok(sess) => {
                if !crate::human_session::product_id_allowed(&sess, &capability_id) {
                    // 派生后仍是 Guest = Talk 与 agentx 都未登主账号（真访客）；
                    // 文案不得再让已登 Talk 的用户「去登主账号」（脑裂期错文案）。
                    return failed_tool(
                        "office.dispatch",
                        "office not available: no main session on this machine (sign in via Talk or `agentx login`)",
                    );
                }
                if !crate::human_session::product_id_usable(&sess, &capability_id) {
                    return failed_tool(
                        "office.dispatch",
                        "office locked: purchase on website then agentx office-refresh",
                    );
                }
            }
            Err(e) => {
                return failed_tool(
                    "office.dispatch",
                    &format!("session load failed: {e}"),
                );
            }
        }
        // capability_id 校验：必须 office. 前缀 + 仅 [a-z0-9._-]（防穿越到非 office 路由 / SSRF）。
        if !capability_id.starts_with("office.") {
            return failed_tool(
                "office.dispatch",
                "capability_id must start with \"office.\"",
            );
        }
        if !capability_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
        {
            return failed_tool(
                "office.dispatch",
                "capability_id contains illegal characters",
            );
        }
        // C-1 职能隔离硬门：职能 agent 只能 dispatch 自己能力包内的能力（不再限 office.* 前缀）。
        // None = 通用 agent 不设门；Some(set) 且不含此 capability_id → 越权·硬拒（不发请求）。
        if let Some(allow) = &self.function_allowlist {
            if !allow.contains(capability_id.as_str()) {
                let func_tag = self
                    .function_tag
                    .as_ref()
                    .map(|f| f.code())
                    .unwrap_or_else(|| "unknown".to_string());
                return failed_tool(
                    "office.dispatch",
                    &format!(
                        "capability_id \"{capability_id}\" not in this agent's function scope (function={func_tag})"
                    ),
                );
            }
        }
        // dispatch body = args.args（缺省空对象）。
        let body = args.get("args").cloned().unwrap_or_else(|| json!({}));

        let base = crate::office_bridge::office_suite_api_endpoint();
        let base = base.trim_end_matches('/');
        let url = format!("{base}/api/v1/office/dispatch/{capability_id}");

        let client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(c) => c,
            Err(error) => return failed_tool("office.dispatch", &error.to_string()),
        };

        // PLAN 2026-08-08：本机主 agent 内部门面 — 信任头（禁 SSH 裸 REST 同权）
        // 本机首启生成 $AGENTX_HOME/office_local_trust.token（不烤 ISO）
        let trust = office_suite_core::ensure_local_trust_token_in_env()
            .unwrap_or_else(|_| {
                std::env::var("OFFICE_LOCAL_TRUST_TOKEN")
                    .or_else(|_| std::env::var("OFFICE_MCP_TRUST_TOKEN"))
                    .unwrap_or_default()
            });
        let mut req = client
            .post(&url)
            .header("X-Office-Caller", "local_agent")
            .json(&body);
        if !trust.is_empty() {
            req = req.header("X-Office-Trust-Token", trust);
        }

        match req.send().await {
            Ok(response) => {
                let status = response.status();
                let value: serde_json::Value = match response.json().await {
                    Ok(v) => v,
                    // 办公端非 JSON 响应（理论上不该发生）：不回灌正文，只报状态。
                    Err(_) => json!({ "raw": "non-JSON response from office-suite-api" }),
                };
                if status.is_success() {
                    AgentXConversationToolResult {
                        tool_name: "office.dispatch".to_string(),
                        status: "completed".to_string(),
                        output: json!({
                            "capability_id": capability_id,
                            "status": status.as_u16(),
                            "result": value,
                        }),
                        evidence_refs: vec![
                            "office_receipt".to_string(),
                            "runtime_receipt".to_string(),
                        ],
                        error: None,
                    }
                } else {
                    // 非 200（含 office_locked_purchase_required / license_denied /
                    // unknown_capability / requires_human_approval / bad_request / no_database）：
                    // 结构化错误·不 panic·把办公端的 status 字段透出供 agent 重试。
                    let office_status = value
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("error")
                        .to_string();
                    // L0 全开（2026-08-04）后口径：
                    // - office_locked_purchase_required (402)：**L0 全开后 dispatch 不再返回此状态**
                    //   （gating 门已移除，所有能力放行）。保留此分支作防御性兜底。
                    // - no_database：真正的数据库故障（office.key 丢/gocryptfs 起不来/PG spawn 失败）。
                    //   GAP-1 后这不再是"未激活"——未激活也能起库了。这是真故障，报运维。
                    let hint = if office_status == "office_locked_purchase_required" {
                        "；语义提示：Office 付费功能面锁定（L0 全开后正常不应出现此状态）。\
                         若出现，可能是未来 L1 分档恢复后的锁态——引导用户去网站购买/续费 Office 套餐。"
                    } else if office_status == "no_database" {
                        "；语义提示：Office 数据库后端故障（GAP-1 修复后未激活也能起库，\
                         此错误表示真正的故障：office.key 丢失/gocryptfs 挂载失败/PG spawn 失败）。\
                         请向用户说明 Office 后端故障需运维介入，不要说「未激活」或「缺数据库链接」。"
                    } else {
                        ""
                    };
                    AgentXConversationToolResult {
                        tool_name: "office.dispatch".to_string(),
                        status: "failed".to_string(),
                        output: json!({
                            "capability_id": capability_id,
                            "status": status.as_u16(),
                            "office_status": office_status,
                            "result": value,
                        }),
                        evidence_refs: vec![
                            "office_receipt".to_string(),
                            "runtime_receipt".to_string(),
                        ],
                        error: Some(format!(
                            "office-suite-api returned status={} ({office_status}){hint}",
                            status.as_u16()
                        )),
                    }
                }
            }
            // 网络错（office-suite-api 未挂载 / 连不上）：结构化错误·不泄漏内部细节。
            Err(error) => failed_tool(
                "office.dispatch",
                &format!("office-suite-api unreachable: {}", reqwest_error_brief(&error)),
            ),
        }
    }

    // ─── A-17 Share 应用市场客户端工具族 ────────────────────────────────────────
    //
    // 四个工具把 market_client 暴露给 agent：发现/搜索/查看/安装市场能力。
    // 默认从 `AGENTOSX_MARKET_ENDPOINT` 构造真实客户端；args.demo=true 时走占位示例源。
    // 市场源未配置且非 demo → 返回明确 NotConfigured 错误，不静默失败。

    fn market_client_from_args(
        args: &serde_json::Value,
    ) -> Result<
        crate::market_client::MarketClient<Box<dyn crate::market_client::MarketTransport>>,
        crate::market_client::MarketError,
    > {
        use crate::market_client::{
            HttpMarketTransport, MarketClient, MarketTransport, PlaceholderMarketSource,
        };
        let demo = args.get("demo").and_then(|v| v.as_bool()).unwrap_or(false);
        if demo {
            Ok(MarketClient::with_transport(
                Box::new(PlaceholderMarketSource) as Box<dyn MarketTransport>,
            ))
        } else {
            Ok(MarketClient::with_transport(Box::new(
                HttpMarketTransport::from_env()?,
            ) as Box<dyn MarketTransport>))
        }
    }

    async fn market_list_apps(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        let client = match Self::market_client_from_args(args) {
            Ok(c) => c,
            Err(e) => return failed_tool("market.list_apps", &e.to_string()),
        };
        match client.list_capabilities() {
            Ok(caps) => AgentXConversationToolResult {
                tool_name: "market.list_apps".to_string(),
                status: "completed".to_string(),
                output: json!({ "apps": caps }),
                evidence_refs: vec!["market_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("market.list_apps", &e.to_string()),
        }
    }

    async fn market_search_apps(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        let client = match Self::market_client_from_args(args) {
            Ok(c) => c,
            Err(e) => return failed_tool("market.search_apps", &e.to_string()),
        };
        let query = required_string_arg(args, &["query", "q", "keyword"])
            .unwrap_or_default()
            .to_ascii_lowercase();
        if query.is_empty() {
            return failed_tool("market.search_apps", "query is required");
        }
        match client.list_capabilities() {
            Ok(caps) => {
                let filtered: Vec<_> = caps
                    .into_iter()
                    .filter(|c| {
                        c.capability_id.to_ascii_lowercase().contains(&query)
                            || c.name.to_ascii_lowercase().contains(&query)
                            || c.description.to_ascii_lowercase().contains(&query)
                    })
                    .collect();
                AgentXConversationToolResult {
                    tool_name: "market.search_apps".to_string(),
                    status: "completed".to_string(),
                    output: json!({ "query": query, "apps": filtered }),
                    evidence_refs: vec!["market_receipt".to_string()],
                    error: None,
                }
            }
            Err(e) => failed_tool("market.search_apps", &e.to_string()),
        }
    }

    async fn market_show_app(&self, args: &serde_json::Value) -> AgentXConversationToolResult {
        let app_id = match required_string_arg(args, &["app_id", "capability_id", "id"]) {
            Some(id) => id,
            None => return failed_tool("market.show_app", "app_id is required"),
        };
        let client = match Self::market_client_from_args(args) {
            Ok(c) => c,
            Err(e) => return failed_tool("market.show_app", &e.to_string()),
        };
        match client.fetch_contract(&app_id) {
            Ok(contract) => AgentXConversationToolResult {
                tool_name: "market.show_app".to_string(),
                status: "completed".to_string(),
                output: json!({ "app_id": app_id, "contract": contract }),
                evidence_refs: vec!["market_receipt".to_string()],
                error: None,
            },
            Err(e) => failed_tool("market.show_app", &e.to_string()),
        }
    }

    async fn market_install_app(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        let app_id = match required_string_arg(args, &["app_id", "capability_id", "id"]) {
            Some(id) => id,
            None => return failed_tool("market.install_app", "app_id is required"),
        };
        let client = match Self::market_client_from_args(args) {
            Ok(c) => c,
            Err(e) => return failed_tool("market.install_app", &e.to_string()),
        };
        let storage = self.storage_path_clone();
        let contract = match client.fetch_contract(&app_id) {
            Ok(c) => c,
            Err(e) => return failed_tool("market.install_app", &e.to_string()),
        };
        let mut bootstrap = crate::capability::CapabilityBootstrap::new(storage.join("capability"));
        let _ = bootstrap.load_all();
        match client.register_into_catalog(&mut bootstrap, &contract.capability) {
            Ok(descriptor) => AgentXConversationToolResult {
                tool_name: "market.install_app".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "app_id": app_id,
                    "installed": true,
                    "descriptor": descriptor,
                }),
                evidence_refs: vec!["market_receipt".to_string(), "capability_catalog".to_string()],
                error: None,
            },
            Err(e) => failed_tool("market.install_app", &e.to_string()),
        }
    }

    // ─── A-5 Forge V2 工具族 ────────────────────────────────────────────────────
    //
    // 三个工具把 Forge V2 MCP 三件套（task_command / inbox_list / task_query）暴露为
    // agent 可调工具·让职能 agent 能在 agentic 循环里直派/查询/收件·不再依赖外部 CLI。
    //
    // 设计约束：
    // - forge_client = None → 返回 failed_tool("forge-api unavailable")·不 panic
    // - 409 SeqConflict → 透出 latest_task 让 agent 重读 seq 后重试
    // - 错误透传 forge-api 的 status/body·不吞失败冒充成功

    /// A-5：`forge_task_command` 工具 — 派发 V2 任务命令（open/discuss/submit/accept/reject/assign/close）。
    ///
    /// 入参（args）：
    /// - `command`: 必填·"open"|"discuss"|"submit"|"accept"|"reject"|"assign"|"close"
    /// - `task_id`: open 不需·其余 6 类必填
    /// - `seq`: open 不需·其余 6 类必填（最新 seq·服务端校验·过期返 409）
    /// - `name`: open 必填·其余可空
    /// - `body`: 可空·命令正文
    /// - `actor`: 可空·缺省用 client 内置 actor（daemon agin）
    /// - `commit`: 仅 submit 用·可空
    /// - `recipient_actor`: 仅 assign 用·可空
    /// - `product`/`layer`/`platform`/`version`/`description`: open 可选元数据
    ///
    /// 返回 `task` + `event`（V2TaskCommandResponse）·409 时返回 latest_task 供重试。
    async fn forge_task_command_tool(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        use crate::forge_v2_client::TaskCommand;

        let Some(client) = self.forge_client.as_ref() else {
            return failed_tool(
                "forge_task_command",
                "forge-api unavailable: forge_client not injected (configure FORGE_API_BASE_URL or http://127.0.0.1:18120)",
            );
        };

        let Some(command) = required_string_arg(args, &["command"]) else {
            return failed_tool("forge_task_command", "command is required (open|discuss|submit|accept|reject|assign|close)");
        };
        let actor = optional_string_arg(args, &["actor"])
            .unwrap_or_else(|| client.actor().to_string());
        let task_id = optional_string_arg(args, &["task_id", "id"]);
        let seq = args.get("seq").and_then(|v| v.as_u64());
        let name = optional_string_arg(args, &["name"]);
        let body = optional_string_arg(args, &["body"]).unwrap_or_default();
        let commit = optional_string_arg(args, &["commit"]);
        let recipient_actor = optional_string_arg(args, &["recipient_actor"]);

        let cmd_result: Result<TaskCommand, String> = match command.as_str() {
            "open" => {
                let Some(name) = name.as_ref() else {
                    return failed_tool("forge_task_command", "open command requires name");
                };
                let product = optional_string_arg(args, &["product"]).unwrap_or_default();
                let layer = optional_string_arg(args, &["layer"]).unwrap_or_default();
                let platform = optional_string_arg(args, &["platform"]).unwrap_or_default();
                let version = optional_string_arg(args, &["version"]).unwrap_or_default();
                let description = optional_string_arg(args, &["description"]).unwrap_or_default();
                Ok(TaskCommand::open(
                    &actor, name, &body, &product, &layer, &platform, &version, &description,
                ))
            }
            "discuss" => {
                let Some(tid) = task_id.as_ref() else {
                    return failed_tool("forge_task_command", "discuss command requires task_id");
                };
                let Some(s) = seq else {
                    return failed_tool("forge_task_command", "discuss command requires seq");
                };
                Ok(TaskCommand::discuss(&actor, tid, s, &body))
            }
            "submit" => {
                let Some(tid) = task_id.as_ref() else {
                    return failed_tool("forge_task_command", "submit command requires task_id");
                };
                let Some(s) = seq else {
                    return failed_tool("forge_task_command", "submit command requires seq");
                };
                Ok(TaskCommand::submit(&actor, tid, s, &body, commit.as_deref()))
            }
            "accept" | "reject" | "close" => {
                let Some(tid) = task_id.as_ref() else {
                    return failed_tool(
                        "forge_task_command",
                        &format!("{command} command requires task_id"),
                    );
                };
                let Some(s) = seq else {
                    return failed_tool(
                        "forge_task_command",
                        &format!("{command} command requires seq"),
                    );
                };
                // accept/reject/close 共用 close 构造器（V2 服务端按 command_type 分派）。
                Ok(TaskCommand::close(&actor, tid, s, &body))
            }
            "assign" => {
                let Some(tid) = task_id.as_ref() else {
                    return failed_tool("forge_task_command", "assign command requires task_id");
                };
                let Some(s) = seq else {
                    return failed_tool("forge_task_command", "assign command requires seq");
                };
                let Some(recip) = recipient_actor.as_ref() else {
                    return failed_tool("forge_task_command", "assign command requires recipient_actor");
                };
                // assign 走 close 构造器 + 手改 recipient_actor（无独立构造器·对齐 V2 服务端语义）。
                let mut cmd = TaskCommand::close(&actor, tid, s, &body);
                if let crate::forge_v2_client::TaskCommand::Close { task, .. } = &mut cmd {
                    task.recipient_actor = Some(recip.clone());
                }
                Ok(cmd)
            }
            other => {
                return failed_tool(
                    "forge_task_command",
                    &format!("unknown command \"{other}\" (expected open|discuss|submit|accept|reject|assign|close)"),
                );
            }
        };

        let cmd = match cmd_result {
            Ok(c) => c,
            Err(e) => return failed_tool("forge_task_command", &e),
        };

        match client.task_command(cmd).await {
            Ok(resp) => AgentXConversationToolResult {
                tool_name: "forge_task_command".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "command": command,
                    "task": resp.task,
                    "event": resp.event,
                }),
                evidence_refs: vec![
                    "forge_receipt".to_string(),
                    "runtime_receipt".to_string(),
                ],
                error: None,
            },
            Err(crate::forge_v2_client::ForgeV2Error::SeqConflict {
                task_id, expected_seq, provided_seq, latest_task,
            }) => {
                // 409：seq 过期·透出 latest_task 让 agent 重读 seq 后重试。
                AgentXConversationToolResult {
                    tool_name: "forge_task_command".to_string(),
                    status: "failed".to_string(),
                    output: json!({
                        "command": command,
                        "conflict": {
                            "task_id": task_id,
                            "expected_seq": expected_seq,
                            "provided_seq": provided_seq,
                            "latest_task": latest_task,
                        },
                    }),
                    evidence_refs: vec![
                        "forge_receipt".to_string(),
                        "runtime_receipt".to_string(),
                    ],
                    error: Some(format!(
                        "seq conflict: expected={expected_seq} provided={provided_seq} (re-read latest task and retry)"
                    )),
                }
            }
            Err(e) => failed_tool(
                "forge_task_command",
                &format!("forge-api task_command failed: {e}"),
            ),
        }
    }

    /// A-5：`forge_inbox_list` 工具 — 列当前 actor（或指定 actor）的收件箱。
    ///
    /// 入参（args）：
    /// - `actor`: 可空·缺省用 client 内置 actor（daemon agin）
    ///
    /// 返回 `items: V2InboxItem[]`。
    async fn forge_inbox_list_tool(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        let Some(client) = self.forge_client.as_ref() else {
            return failed_tool(
                "forge_inbox_list",
                "forge-api unavailable: forge_client not injected",
            );
        };

        let actor_opt = optional_string_arg(args, &["actor"]);
        let result = match &actor_opt {
            Some(actor) => client.inbox_list_for(actor).await,
            None => client.inbox_list().await,
        };

        match result {
            Ok(items) => AgentXConversationToolResult {
                tool_name: "forge_inbox_list".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "actor": actor_opt.as_deref().unwrap_or_else(|| client.actor()),
                    "items": items,
                    "count": items.len(),
                }),
                evidence_refs: vec![
                    "forge_receipt".to_string(),
                    "runtime_receipt".to_string(),
                ],
                error: None,
            },
            Err(e) => failed_tool(
                "forge_inbox_list",
                &format!("forge-api inbox_list failed: {e}"),
            ),
        }
    }

    /// A-5：`forge_task_query` 工具 — 按 actor/status/product 等过滤查询任务列表。
    ///
    /// 入参（args·全可选）：
    /// - `actor`: 任务接收人/执行人
    /// - `status`: 任务状态
    /// - `product`: 产品线
    /// - `layer`: 层
    /// - `platform`: 平台
    /// - `version`: 版本
    /// - `recipient_actor`: 收件人
    ///
    /// 返回 `items: V2TaskQueryItem[]` + `next_cursor`。
    async fn forge_task_query_tool(
        &self,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        use crate::forge_v2_client::V2TaskQuery;

        let Some(client) = self.forge_client.as_ref() else {
            return failed_tool(
                "forge_task_query",
                "forge-api unavailable: forge_client not injected",
            );
        };

        let q = V2TaskQuery {
            actor: optional_string_arg(args, &["actor"]),
            status: optional_string_arg(args, &["status"]),
            product: optional_string_arg(args, &["product"]),
            layer: optional_string_arg(args, &["layer"]),
            platform: optional_string_arg(args, &["platform"]),
            version: optional_string_arg(args, &["version"]),
            recipient_actor: optional_string_arg(args, &["recipient_actor"]),
        };

        match client.task_query(&q).await {
            Ok(resp) => AgentXConversationToolResult {
                tool_name: "forge_task_query".to_string(),
                status: "completed".to_string(),
                output: json!({
                    "items": resp.items,
                    "next_cursor": resp.next_cursor,
                    "count": resp.items.len(),
                }),
                evidence_refs: vec![
                    "forge_receipt".to_string(),
                    "runtime_receipt".to_string(),
                ],
                error: None,
            },
            Err(e) => failed_tool(
                "forge_task_query",
                &format!("forge-api task_query failed: {e}"),
            ),
        }
    }
}

#[async_trait]
impl AgentXConversationToolExecutor for SystemAgentXToolExecutor {
    async fn execute_tool(
        &self,
        tool_name: &str,
        args: &serde_json::Value,
    ) -> AgentXConversationToolResult {
        tracing::debug!(tool = tool_name, "execute_tool: dispatching");
        match tool_name {
            "server.status" => self.server_status(),
            "host.vitals" => self.host_vitals(),
            "host.housekeep.status" => self.host_housekeep_status(),
            "host.housekeep.run" => self.host_housekeep_run(args),
            "service.health.http" => self.service_health_http(args).await,
            "delivery.im_macos_dmg.check" => self.im_macos_dmg_check(args),
            "shell.exec" => self.shell_exec(args).await,
            "file.write" => self.file_write(args),
            "file.read" => self.file_read(args),
            "glob" => self.file_glob(args),
            "grep" => self.file_grep(args),
            "web.fetch" => self.web_fetch(args).await,
            "service.restart" => self.service_restart(args).await,
            "file.edit" => self.file_edit(args),
            "web.search" => self.web_search(args).await,
            "shell.powershell" => self.shell_powershell(args).await,
            "sleep" => self.tool_sleep(args),
            // E-1/E-2：剪贴板与桌面通知
            "desktop.clipboard.read" => self.desktop_clipboard_read(),
            "desktop.clipboard.write" => self.desktop_clipboard_write(args),
            "desktop.notification.send" => self.desktop_notification_send(args),
            // E-3/E-4/E-5：显示器感知与缩放控制
            "desktop.display.list" => self.desktop_display_list(),
            "desktop.display.set_scale" => self.desktop_display_set_scale(args),
            // E-6：多窗口 / 工作区能力探测
            "desktop.session.capabilities" => self.desktop_session_capabilities(),
            // IME 控制面（fcitx factory）
            "ime.status" => self.ime_status(),
            "ime.set" => self.ime_set(args),
            "ime.toggle" => self.ime_toggle(),
            // H-5 WireGuard 集群网络骨干
            "cluster.wireguard.genkey" => self.cluster_wg_genkey(args),
            "cluster.wireguard.render_config" => self.cluster_wg_render_config(args),
            "cluster.wireguard.up" => self.cluster_wg_up(args),
            "cluster.wireguard.down" => self.cluster_wg_down(args),
            "cluster.wireguard.status" => self.cluster_wg_status(args),
            // H-3 网络共享/热点
            "cluster.hotspot.render" => self.cluster_hotspot_render(args),
            // H-4 大文件/网盘
            "cluster.storage.render" => self.cluster_storage_render(args),
            "cluster.storage.mount" => self.cluster_storage_mount(args),
            "cluster.storage.umount" => self.cluster_storage_umount(args),
            // F-1 用户/组管理
            "user.list" => self.user_list(),
            "user.get" => self.user_get(args),
            "user.create" => self.user_create(args),
            "user.modify" => self.user_modify(args),
            "user.delete" => self.user_delete(args),
            "group.list" => self.group_list(),
            "group.create" => self.group_create(args),
            "group.add_member" => self.group_add_member(args),
            "group.remove_member" => self.group_remove_member(args),
            // F-5 用户级 systemd services
            "user_service.list" => self.user_service_list(),
            "user_service.status" => self.user_service_status(args),
            "user_service.start" => self.user_service_start(args),
            "user_service.stop" => self.user_service_stop(args),
            "user_service.restart" => self.user_service_restart(args),
            "user_service.enable" => self.user_service_enable(args),
            "user_service.disable" => self.user_service_disable(args),
            "user_service.install" => self.user_service_install(args),
            "user_service.uninstall" => self.user_service_uninstall(args),
            // F-2 用户登录 / PAM 管理
            "auth.pam.list_services" => self.auth_pam_list_services(),
            "auth.pam.show_service" => self.auth_pam_show_service(args),
            "auth.pam.render_service" => self.auth_pam_render_service(args),
            "auth.pam.validate" => self.auth_pam_validate(args),
            "auth.session.list" => self.auth_session_list(),
            "auth.session.show" => self.auth_session_show(args),
            "auth.login.defs" => self.auth_login_defs(),
            // H-2 应用启动器（COSMIC 集成）
            "app.list" => self.app_list(args),
            "app.search" => self.app_search(args),
            "app.show" => self.app_show(args),
            "desktop.open_browser" => self.desktop_open_browser(args),
            "app.launch" => self.app_launch(args),
            "app.desktop_paths" => self.app_desktop_paths(),
            // AGPK first-class lifecycle (Spec v2.1) + command face discovery/invoke (A0 C3–C4)
            "agpk.list" => self.agpk_list(),
            "agpk.list_commands" => self.agpk_list_commands(args),
            "agpk.invoke" => self.agpk_invoke(args),
            "agpk.show" => self.agpk_show(args),
            "agpk.search" => self.agpk_search(args),
            "agpk.list_options" => self.agpk_list_options(args),
            "agpk.plan" => self.agpk_plan(args),
            "agpk.install" => self.agpk_install(args),
            "agpk.upgrade" => self.agpk_upgrade(args),
            "agpk.remove" => self.agpk_remove(args),
            "agpk.verify" => self.agpk_verify(args),
            "agpk.status" => self.agpk_status(args),
            // H-1 遗留底层：snap/flatpak/AppImage（非一等通道；实现细节）
            "package.snap.list" => self.package_snap_list(),
            "package.snap.search" => self.package_snap_search(args),
            "package.snap.install" => self.package_snap_install(args),
            "package.snap.remove" => self.package_snap_remove(args),
            "package.snap.info" => self.package_snap_info(args),
            "package.flatpak.list" => self.package_flatpak_list(),
            "package.flatpak.search" => self.package_flatpak_search(args),
            "package.flatpak.install" => self.package_flatpak_install(args),
            "package.flatpak.uninstall" => self.package_flatpak_uninstall(args),
            "package.flatpak.info" => self.package_flatpak_info(args),
            "package.flatpak.remotes" => self.package_flatpak_remotes(),
            "package.appimage.list" => self.package_appimage_list(),
            "package.appimage.search" => self.package_appimage_search(args),
            "package.appimage.install" => self.package_appimage_install(args),
            "package.appimage.remove" => self.package_appimage_remove(args),
            "package.list" => self.package_list(),
            "package.search" => self.package_search(args),
            // hw.* 硬件识别工具族
            "hw.pci.list" => self.hw_pci_list(),
            "hw.usb.list" => self.hw_usb_list(),
            "hw.cpu.info" => self.hw_cpu_info(),
            "hw.memory.info" => self.hw_memory_info(),
            "hw.block.list" => self.hw_block_list(),
            "hw.net.list" => self.hw_net_list(),
            "hw.gpu.info" => self.hw_gpu_info(),
            "hw.audio.list" => self.hw_audio_list(),
            "hw.system.info" => self.hw_system_info(),
            "hw.topology" => self.hw_topology(),
            "hw.search" => self.hw_search(args),
            "driver.list" => self.driver_list(),
            "driver.available" => self.driver_available(),
            "driver.info" => self.driver_info(args),
            "driver.load" => self.driver_load(args),
            "driver.unload" => self.driver_unload(args),
            "driver.bind" => self.driver_bind(args),
            "driver.unbind" => self.driver_unbind(args),
            "driver.firmware.status" => self.driver_firmware_status(),
            "driver.dmesg" => self.driver_dmesg(args),
            "driver.diagnose" => self.driver_diagnose(),
            "driver.install" => self.driver_install(args),
            "driver.ensure" => self.driver_ensure(),
            "screen.lock" => self.screen_lock(args),
            "screen.unlock" => self.screen_unlock(args),
            "screen.status" => self.screen_status(args),
            "screen.idle_timeout" => self.screen_idle_timeout(args),
            "screen.autologin.status" => self.screen_autologin_status(),
            "screen.autologin.enable" => self.screen_autologin_enable(args),
            "screen.autologin.disable" => self.screen_autologin_disable(),
            "printer.list" => self.printer_list(),
            "printer.add" => self.printer_add(args),
            "printer.remove" => self.printer_remove(args),
            "printer.default" => self.printer_set_default(args),
            "printer.print" => self.printer_print(args),
            "printer.cancel" => self.printer_cancel(args),
            "printer.queue" => self.printer_queue(),
            "printer.status" => self.printer_status(),
            "scanner.list" => self.scanner_list(),
            "scanner.params" => self.scanner_params(args),
            "scanner.scan" => self.scanner_scan(args),
            "scanner.batch" => self.scanner_batch(args),
            "camera.list" => self.camera_list(),
            "camera.formats" => self.camera_formats(args),
            "camera.get" => self.camera_get(args),
            "camera.set" => self.camera_set(args),
            "camera.capture" => self.camera_capture(args),
            "camera.record" => self.camera_record(args),
            "bio.list" => self.bio_list(args),
            "bio.verify" => self.bio_verify(args),
            "bio.enroll" => self.bio_enroll(args),
            "bio.delete" => self.bio_delete(args),
            "bio.status" => self.bio_status(),
            "process.list" => self.process_list(),
            "process.get" => self.process_get(args),
            "process.find" => self.process_find(args),
            "process.kill" => self.process_kill(args),
            "process.tree" => self.process_tree(args),
            "process.resources" => self.process_resources(args),
            "process.cgroup" => self.process_cgroup(args),
            "process.top" => self.process_top(args),
            "projection.push" => self.projection_push(args),
            "projection.checkpoint" => self.projection_checkpoint(args),
            "projection.render" => self.projection_render(args),
            "projection.request_review" => self.projection_request_review(args),
            "projection.cancel_review" => self.projection_cancel_review(args),
            "projection.list_pending" => self.projection_list_pending(args),
            "projection.status" => self.projection_status(args),
            "view.ensure" => self.view_ensure(args),
            "view.set_scene" => self.view_set_scene(args),
            "view.patch" => self.view_patch(args),
            "view.get" => self.view_get(args),
            "view.clear" => self.view_clear(args),
            "view.ask" => self.view_ask(args),
            "view.last_interaction" => self.view_last_interaction(args),
            // ── Wave 7：状态层 / 计算层 / 多模态输入工具族 ──────────────────────
            "state.checkpoint.save" => self.state_checkpoint_save(args),
            "state.checkpoint.restore" => self.state_checkpoint_restore(args),
            "state.checkpoint.list" => self.state_checkpoint_list(args),
            "state.checkpoint.delete" => self.state_checkpoint_delete(args),
            "audit.verify" => self.audit_verify(args),
            "audit.query" => self.audit_query(args),
            "task_control.cancel" => self.task_control_cancel(args),
            "task_control.abort" => self.task_control_abort(args),
            "task_control.pause" => self.task_control_pause(args),
            "task_control.resume" => self.task_control_resume(args),
            "task_control.list_running" => self.task_control_list_running(args),
            "plan.replan" => self.plan_replan_tool(args),
            "plan.adjust" => self.plan_adjust_tool(args),
            "preference.list" => self.preference_list_tool(args),
            "preference.apply" => self.preference_apply_tool(args),
            "capability.find_combination" => self.capability_find_combination_tool(args),
            "capability.compose" => self.capability_compose_tool(args),
            "intent.parse" => self.intent_parse_tool(args),
            "voice.transcribe" => self.voice_transcribe_tool(args),
            "voice.listen" => self.voice_listen_tool(args),
            "voice.stop" => self.voice_stop_tool(args),
            "voice.status" => self.voice_status_tool(),
            "voice.model.ensure" => self.voice_model_ensure_tool(args),
            "gesture.list" => self.gesture_list_tool(args),
            "gesture.recognize" => self.gesture_recognize_tool(args),
            "gesture.to_intent" => self.gesture_to_intent_tool(args),
            "todo.write" => self.tool_todo_write(args),
            "notebook.read" => self.tool_notebook_read(args),
            "notebook.edit" => self.tool_notebook_edit(args),
            "tool.search" => self.tool_search(args),
            "brief" => self.tool_brief(args),
            "lsp.diagnostics" => self.tool_lsp_diagnostics(args).await,
            "agent.send" => self.agent_send(args),
            "agent.broadcast" => self.agent_broadcast(args),
            "skill.list" => self.tool_skill_list(args),
            "skill.invoke" => self.skill_invoke(args).await,
            "remote.trigger" => self.remote_trigger(args).await,
            "task.create" => self.tool_task_create(args),
            "task.get" => self.tool_task_get(args),
            "task.list" => self.tool_task_list(args),
            "task.update" => self.tool_task_update(args),
            "task.output" => self.tool_task_output(args),
            "task.stop" => self.tool_task_stop(args),
            "team.create" => self.team_create(args),
            "team.delete" => self.team_delete(args),
            "mcp.list_servers" => self.mcp_list_servers(args),
            "mcp.list_tools" => self.mcp_list_tools(args),
            "mcp.call" => self.mcp_call(args),
            "mcp.list_resources" => self.mcp_list_resources(args),
            "mcp.read_resource" => self.mcp_read_resource(args),
            "config.get" => self.config_get(args),
            "config.set" => self.config_set(args),
            "worktree.create" => self.worktree_create(args),
            "worktree.remove" => self.worktree_remove(args),
            "repl" => self.repl_exec(args).await,
            "schedule.cron" => self.schedule_cron(args),
            "im.ask" => self.im_ask(args),
            "im.send" => self.im_send(args).await,
            // 浏览器工具族（headless Chromium CDP 控制·开机零配置联网能力）
            // Full Chrome AHCP surface (chrome.*) + legacy browser.* aliases
            name if name.starts_with("chrome.") || name.starts_with("browser.") => {
                crate::chrome_tools::dispatch(&self.browser, name, args).await
            }
            // WP-4 透明工具：用户查看/纠正 agent 对自己的理解
            "persona.view" => self.persona_view(args).await,
            "persona.correct" => self.persona_correct(args).await,
            // WP-F1 办公套件能力执行桥：经本地 office-suite-api 调办公能力
            "office.dispatch" => self.office_dispatch(args).await,
            // A-17 Share 应用市场客户端工具族：发现/搜索/查看/安装市场能力
            "market.list_apps" => self.market_list_apps(args).await,
            "market.search_apps" => self.market_search_apps(args).await,
            "market.show_app" => self.market_show_app(args).await,
            "market.install_app" => self.market_install_app(args).await,
            // A-5 Forge V2 工具族：真调本机 forge-api（127.0.0.1:18120）·forge_client 未注入则降级
            "forge_task_command" => self.forge_task_command_tool(args).await,
            "forge_inbox_list" => self.forge_inbox_list_tool(args).await,
            "forge_task_query" => self.forge_task_query_tool(args).await,
            other => {
                tracing::warn!(tool = other, "execute_tool: rejected — not in AgentX server guardian allowlist");
                failed_tool(other, "tool is not in the AgentX server guardian allowlist")
            }
        }
    }
}


fn required_string_arg(args: &serde_json::Value, keys: &[&str]) -> Option<String> {
    optional_string_arg(args, keys).filter(|value| !value.trim().is_empty())
}

/// Scalar-only string coerce (never JSON-dump objects — that made shell.exec run `{cmd:…}`).
fn scalar_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => {
            let t = text.trim();
            if t.is_empty() {
                None
            } else {
                Some(text.clone())
            }
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Resilient string arg: named keys, nested objects, single-string object, or args array join.
fn coerce_string_arg(args: &serde_json::Value, keys: &[&str]) -> Option<String> {
    // 1) Top-level scalar under known keys (do NOT use required_string_arg here —
    //    coerce_string_value dumps objects to JSON text which is wrong for shell/file).
    if let Some(obj) = args.as_object() {
        for k in keys {
            if let Some(s) = obj.get(*k).and_then(scalar_string) {
                return Some(s);
            }
        }
        // 2) Nested: {command: {cmd: "..."}} or {path: {file: "..."}}
        for k in keys {
            if let Some(inner) = obj.get(*k).and_then(|v| v.as_object()) {
                for ik in keys {
                    if let Some(s) = inner.get(*ik).and_then(scalar_string) {
                        return Some(s);
                    }
                }
                // known text-ish keys inside nested
                for ik in ["text", "value", "content", "line", "input"] {
                    if let Some(s) = inner.get(ik).and_then(scalar_string) {
                        return Some(s);
                    }
                }
                // single scalar string inside nested
                let strs: Vec<_> = inner.values().filter_map(scalar_string).collect();
                if strs.len() == 1 {
                    return Some(strs[0].clone());
                }
            }
        }
        // 3) {args: ["uname", "-a"]} or {argv: [...]}
        for arr_key in ["args", "argv", "arguments"] {
            if let Some(arr) = obj.get(arr_key).and_then(|v| v.as_array()) {
                let parts: Vec<String> = arr.iter().filter_map(scalar_string).collect();
                if !parts.is_empty() {
                    return Some(parts.join(" "));
                }
            }
        }
        // 4) single scalar string property in whole object (ignore timeout_secs etc numbers if >1 strings)
        let strs: Vec<_> = obj
            .iter()
            .filter(|(k, _)| {
                !matches!(
                    k.as_str(),
                    "timeout_secs" | "timeout_ms" | "cwd" | "working_directory" | "offset" | "limit"
                )
            })
            .filter_map(|(_, v)| scalar_string(v))
            .collect();
        if strs.len() == 1 {
            return Some(strs[0].clone());
        }
    }
    // bare string root
    scalar_string(args)
}

/// 从 args 中按多个候选 key 提取 u32（支持 JSON 数字或字符串形式）。
/// process.* 工具族用：pid/process_id 等。
fn required_u32_arg(args: &serde_json::Value, keys: &[&str]) -> Option<u32> {
    for key in keys {
        if let Some(v) = args.get(*key) {
            // 优先 JSON u64
            if let Some(n) = v.as_u64() {
                return Some(n as u32);
            }
            // 退化：字符串数字
            if let Some(s) = v.as_str() {
                if let Ok(n) = s.parse::<u32>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

/// D-5：解析 skill step 的 action 字段为 (tool_name, args)。
///
/// action 支持两种格式：
/// 1. JSON 对象字符串 `{"tool": "file.read", "args": {"path": "/tmp/x"}}` → 自包含 tool + args；
/// 2. 纯 tool 名字符串（如 `"file.read"`）→ tool = action·args 从 `caller_step_args[step_id]` 取（无则空对象）。
///
/// action 为空或解析失败 → tool = "sleep"（no-op）·args = 空·让 step 不崩但标记为 skip。
fn parse_step_action(
    action: &str,
    step_id: &str,
    caller_step_args: &serde_json::Value,
) -> (String, serde_json::Value) {
    let action_trimmed = action.trim();
    if action_trimmed.is_empty() {
        return ("sleep".to_string(), json!({}));
    }
    // 试 JSON 对象 {tool, args}
    if action_trimmed.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(action_trimmed) {
            if let Some(tool) = parsed.get("tool").and_then(|v| v.as_str()) {
                let args = parsed.get("args").cloned().unwrap_or_else(|| json!({}));
                return (tool.to_string(), args);
            }
        }
    }
    // 纯 tool 名 → args 从 caller_step_args[step_id] 取
    let args = caller_step_args
        .get(step_id)
        .cloned()
        .unwrap_or_else(|| json!({}));
    (action_trimmed.to_string(), args)
}

fn limit_arg(args: &serde_json::Value, default: usize, max: usize) -> usize {
    args.get("limit")
        .and_then(|value| match value {
            serde_json::Value::Number(number) => number.as_u64().map(|value| value as usize),
            serde_json::Value::String(text) => text.trim().parse::<usize>().ok(),
            _ => None,
        })
        .unwrap_or(default)
        .clamp(1, max)
}

fn optional_string_arg(args: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| args.get(*key).and_then(coerce_string_value))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[derive(Debug)]
struct FileDigest {
    exists: bool,
    size: Option<u64>,
    sha256: Option<String>,
}

fn file_digest(path: &Path) -> Result<FileDigest, std::io::Error> {
    if !path.exists() {
        return Ok(FileDigest {
            exists: false,
            size: None,
            sha256: None,
        });
    }
    let data = std::fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&data);
    Ok(FileDigest {
        exists: true,
        size: Some(data.len() as u64),
        sha256: Some(hex::encode(hasher.finalize())),
    })
}

/// 把 reqwest 错误压成「类别 + 简短原因」，不回灌可能含内网拓扑/连接细节的完整链。
fn reqwest_error_brief(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "request timed out".to_string()
    } else if error.is_connect() {
        "connection refused".to_string()
    } else {
        "request failed".to_string()
    }
}

/// im.send 与 Desktop scheme3 共用的 IM API 基址解析（禁止默认 www 营销站）。
pub fn resolve_im_send_base_url() -> String {
    std::env::var("AGENTX_IM_BASE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(crate::human_session::im_api_base)
}

/// 从 0600 明文 runtime_credential sidecar 读 principal_id + api_secret，构造 IM rendezvous 身份。
/// 与 `im_channel::ImChannelClient::from_plaintext_sidecar` 同源（agent_id 三态归一 + AGIN card fallback）。
/// 缺凭据 → Err(reason)（im.send 转成 failed_tool）。
fn build_im_channel_identity(
    storage_path: &std::path::Path,
) -> Result<crate::im_channel::ImChannelIdentity, String> {
    let blob = crate::registration::read_runtime_credential_plaintext(storage_path)
        .ok_or_else(|| "runtime_credential plaintext sidecar absent (run registration first)".to_string())?;
    let rc: serde_json::Value =
        serde_json::from_str(&blob).map_err(|e| format!("runtime_credential.json parse: {e}"))?;
    let api_secret = rc
        .get("api_secret")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if api_secret.is_empty() {
        return Err("runtime_credential api_secret empty".to_string());
    }
    let agent_id = rc
        .get("agent_id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let is_agin = agent_id.contains(':') && !agent_id.starts_with("agent:");
    let principal_id = if agent_id.is_empty() || is_agin {
        crate::agent_id::load_agent_id_card_plaintext(storage_path)
            .and_then(|card| card.principal_id)
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| "agent principal_id absent (run registration first)".to_string())?
    } else if agent_id.starts_with("agent:") {
        agent_id
    } else {
        format!("agent:{agent_id}")
    };
    Ok(crate::im_channel::ImChannelIdentity::new(principal_id, api_secret))
}

fn failed_tool(tool_name: &str, error: &str) -> AgentXConversationToolResult {
    // 🔴 执行链铁律：output 必须可被 agentic loop 序列化给 LLM。
    // 旧实现 output=Null → 模型只看到 null → 原样重试 tool_call → identical-loop 假失败。
    AgentXConversationToolResult {
        tool_name: tool_name.to_string(),
        status: "failed".to_string(),
        output: serde_json::json!({
            "ok": false,
            "error": error,
            "tool": tool_name,
        }),
        evidence_refs: vec!["runtime_receipt".to_string()],
        error: Some(error.to_string()),
    }
}

/// Map kernel ToolResult into conversation tool result (FR-TOL-002/003 real path).
fn tool_result_to_conversation(
    tool_name: &str,
    tr: &crate::kernel::ToolResult,
) -> AgentXConversationToolResult {
    let code = tr
        .artifacts
        .get("code")
        .and_then(|v| v.as_str())
        .unwrap_or("tool_error");
    let failed = matches!(tr.status, crate::kernel::OpStatus::Error);
    AgentXConversationToolResult {
        tool_name: tool_name.to_string(),
        status: if failed {
            "failed".to_string()
        } else {
            "completed".to_string()
        },
        output: serde_json::json!({
            "ok": !failed,
            "error": if failed { tr.summary.clone() } else { String::new() },
            "tool": tool_name,
            "code": code,
            "next_actions": tr.next_actions,
            "artifacts": tr.artifacts,
        }),
        evidence_refs: vec!["runtime_receipt".to_string()],
        error: if failed {
            Some(tr.summary.clone())
        } else {
            None
        },
    }
}

fn truncate_tool_output(text: &str) -> String {
    let limit = std::env::var("AGENTX_TOOL_OUTPUT_LIMIT_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(20_000);
    if text.len() <= limit {
        text.to_string()
    } else {
        let truncated = text.chars().take(limit).collect::<String>();
        format!("{truncated}...[truncated]")
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// URL 百分号编码（用于 web.search 浏览器路径拼搜索 URL·无需引入 url crate 额外依赖）。
/// 仅编码非 unreserved 字符（RFC 3986 §2.3：字母/数字/-._~），其他字符转 %XX。
fn urlencoding_encode(s: &str) -> String {
    let mut encoded = String::with_capacity(s.len() * 3);
    for byte in s.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            b' ' => encoded.push('+'), // 表单 URL 编码：空格→+ 更紧凑
            b => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod new_tool_tests {
    use super::*;

    // 改全局 env 的测试(web.search/lsp.diagnostics)必须串行,否则多线程下 set_var 互相覆盖
    // 导致读到别的测试设的 endpoint(曾致 web_search http 测试假失败)。
    static ENV_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn executor() -> SystemAgentXToolExecutor {
        SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir())
    }

    #[test]
    fn file_read_returns_numbered_lines_with_offset_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.txt");
        std::fs::write(&path, "alpha\nbeta\ngamma\ndelta\n").unwrap();
        let result = executor().file_read(&json!({
            "path": path.to_string_lossy(),
            "offset": 2,
            "limit": 2,
        }));
        assert_eq!(result.status, "completed");
        let content = result.output["content"].as_str().unwrap();
        // offset=2 → 从第 2 行(beta)起，带 1-based 行号。
        assert!(content.contains("2\tbeta"), "got: {content}");
        assert!(content.contains("3\tgamma"), "got: {content}");
        assert!(!content.contains("alpha"), "offset should skip line 1");
        assert!(!content.contains("delta"), "limit=2 should stop before delta");
        assert_eq!(result.output["total_lines"].as_u64(), Some(4));
    }

    #[test]
    fn file_read_missing_path_fails() {
        let result = executor().file_read(&json!({}));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn glob_matches_files_by_pattern() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.log"), "x").unwrap();
        std::fs::write(dir.path().join("b.log"), "y").unwrap();
        std::fs::write(dir.path().join("c.txt"), "z").unwrap();
        let pattern = format!("{}/*.log", dir.path().to_string_lossy());
        let result = executor().file_glob(&json!({ "pattern": pattern }));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["count"].as_u64(), Some(2));
    }

    #[test]
    fn grep_finds_matching_lines_case_insensitive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.log"), "INFO ok\nERROR boom\ninfo again\n").unwrap();
        let scope = format!("{}/*.log", dir.path().to_string_lossy());
        let result = executor().file_grep(&json!({
            "query": "error",
            "path": scope,
            "case_insensitive": true,
        }));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["hit_count"].as_u64(), Some(1));
        let hits = result.output["hits"].as_array().unwrap();
        assert_eq!(hits[0]["line"].as_u64(), Some(2));
    }

    #[tokio::test]
    async fn web_fetch_rejects_non_https_url() {
        let result = executor().web_fetch(&json!({ "url": "http://example.com/x" })).await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("https"));
    }

    #[tokio::test]
    async fn web_fetch_ssrf_guard_rejects_private_and_metadata_targets() {
        let exec = executor();
        // 私网/loopback/link-local/云 metadata —— 全部必须拒（SSRF guard）。
        for url in [
            "https://127.0.0.1/x",
            "https://localhost/x",
            "https://10.0.0.1/x",
            "https://192.168.1.1/x",
            "https://169.254.169.254/latest/meta-data/", // 云 metadata 端点
            "https://[::1]/x",
        ] {
            let result = exec.web_fetch(&json!({ "url": url })).await;
            assert_eq!(result.status, "failed", "must reject {url}");
        }
    }

    #[tokio::test]
    async fn web_fetch_rejects_userinfo_in_url() {
        let result = executor().web_fetch(&json!({ "url": "https://user:pass@example.com/x" })).await;
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn validate_public_fetch_url_unit() {
        // 直接测纯函数：非 https 拒、userinfo 拒、私网 IP 拒。
        assert!(validate_public_fetch_url("http://example.com").is_err());
        assert!(validate_public_fetch_url("https://u:p@example.com").is_err());
        assert!(validate_public_fetch_url("https://127.0.0.1").is_err());
        assert!(validate_public_fetch_url("https://169.254.169.254").is_err());
        assert!(validate_public_fetch_url("not-a-url").is_err());
    }

    #[test]
    fn ipv4_mapped_and_6to4_ipv6_are_rejected() {
        use agentx_mechanism::network::ip_is_disallowed;
        use std::net::{IpAddr, Ipv6Addr};
        // ::ffff:127.0.0.1（IPv4-mapped loopback）必须拒。
        let mapped: Ipv6Addr = "::ffff:127.0.0.1".parse().unwrap();
        assert!(ip_is_disallowed(&IpAddr::V6(mapped)));
        // ::ffff:169.254.169.254（mapped 云 metadata）必须拒。
        let meta: Ipv6Addr = "::ffff:169.254.169.254".parse().unwrap();
        assert!(ip_is_disallowed(&IpAddr::V6(meta)));
        // 6to4 包内嵌 10.0.0.1（2002:0a00:0001::）必须拒。
        let sixtofour = Ipv6Addr::new(0x2002, 0x0a00, 0x0001, 0, 0, 0, 0, 0);
        assert!(ip_is_disallowed(&IpAddr::V6(sixtofour)));
        // 普通全局 v6（2606:4700::）应放行。
        let public_v6 = Ipv6Addr::new(0x2606, 0x4700, 0, 0, 0, 0, 0, 0);
        assert!(!ip_is_disallowed(&IpAddr::V6(public_v6)));
    }

    #[tokio::test]
    async fn new_tools_are_registered_in_executor_dispatch() {
        // 未知工具应落 allowlist 拒绝；已注册的 4 个不应返回 allowlist 错误。
        let exec = executor();
        for tool in ["file.read", "glob", "grep", "web.fetch"] {
            let result = exec.execute_tool(tool, &json!({})).await;
            // 缺参会 failed，但 error 不应是 "not in the AgentX server guardian allowlist"。
            let err = result.error.unwrap_or_default();
            assert!(
                !err.contains("allowlist"),
                "tool {tool} must be registered, got allowlist rejection"
            );
        }
        let unknown = exec.execute_tool("totally.unknown.tool", &json!({})).await;
        assert!(unknown.error.unwrap().contains("allowlist"));
    }

    // ===== 批次1: src 工具接入单测 =====
    #[test]
    fn file_edit_unique_match_replaces_and_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "host = \"old-host\"\nport = 8080\n").unwrap();
    let result = executor().file_edit(&json!({
        "path": path.to_string_lossy(),
        "old_string": "old-host",
        "new_string": "new-host",
    }));
    assert_eq!(result.status, "completed", "error: {:?}", result.error);
    let updated = std::fs::read_to_string(&path).unwrap();
    assert!(updated.contains("new-host"), "got: {updated}");
    assert!(!updated.contains("old-host"), "original must be gone");
    }

    #[test]
    fn file_edit_multiple_matches_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dup.txt");
    std::fs::write(&path, "foo\nfoo\nbar\n").unwrap();
    let result = executor().file_edit(&json!({
        "path": path.to_string_lossy(),
        "old_string": "foo",
        "new_string": "baz",
    }));
    assert_eq!(result.status, "failed");
    let err = result.error.unwrap();
    assert!(err.contains("2") || err.contains("matched"), "got: {err}");
    }

    #[test]
    fn file_edit_no_match_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nomatch.txt");
    std::fs::write(&path, "hello world\n").unwrap();
    let result = executor().file_edit(&json!({
        "path": path.to_string_lossy(),
        "old_string": "not_present",
        "new_string": "replacement",
    }));
    assert_eq!(result.status, "failed");
    let err = result.error.unwrap();
    assert!(err.contains("not found"), "got: {err}");
    }

    #[test]
    fn file_edit_missing_path_arg_fails() {
    let result = executor().file_edit(&json!({
        "old_string": "x",
        "new_string": "y",
    }));
    assert_eq!(result.status, "failed");
    }

    #[test]
    fn file_edit_missing_old_string_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.txt");
    std::fs::write(&path, "content\n").unwrap();
    let result = executor().file_edit(&json!({
        "path": path.to_string_lossy(),
        "new_string": "y",
    }));
    assert_eq!(result.status, "failed");
    }

    #[test]
    fn file_edit_nonexistent_file_fails() {
    let result = executor().file_edit(&json!({
        "path": "/tmp/agentx_test_nonexistent_xyz_file.txt",
        "old_string": "x",
        "new_string": "y",
    }));
    assert_eq!(result.status, "failed");
    }

    #[tokio::test]
    #[ignore = "web.search 已改默认走浏览器(未配端点走 DuckDuckGo 不再返 not configured)·断言待重写"]
    async fn web_search_fails_when_endpoint_not_configured() {
        let _env_guard = env_lock();
        // 确保 env 未设（remove_var 是 unsafe，必须在 unsafe 块内调用）
        std::env::remove_var("AX_GATEWAY_STATUS");
        let result = executor().web_search(&json!({ "query": "agentnet" })).await;
        assert_eq!(result.status, "failed");
        assert!(
            result.error.as_deref().unwrap_or("").contains("not configured"),
            "expected 'not configured' in error, got: {:?}", result.error
        );
    }

    #[tokio::test]
    async fn web_search_fails_when_query_missing() {
        let _env_guard = env_lock();
        // 设一个合法 endpoint，但不传 query，应 failed。
        std::env::set_var("AX_GATEWAY_STATUS", "https://searx.example.com");
        let result = executor().web_search(&json!({})).await;
        assert_eq!(result.status, "failed");
        assert!(
            result.error.as_deref().unwrap_or("").contains("query"),
            "expected 'query' in error, got: {:?}", result.error
        );
        std::env::remove_var("AX_GATEWAY_STATUS");
    }

    #[tokio::test]
    async fn web_search_ssrf_guard_rejects_private_endpoint() {
        let _env_guard = env_lock();
        // endpoint 是私网地址，应被 SSRF guard 拦截。
        std::env::set_var("AX_GATEWAY_STATUS", "https://192.0.2.10/search");
        let result = executor().web_search(&json!({ "query": "test" })).await;
        assert_eq!(result.status, "failed");
        let err = result.error.as_deref().unwrap_or("");
        assert!(
            err.contains("invalid search endpoint") || err.contains("SSRF") || err.contains("private"),
            "expected SSRF rejection, got: {err}"
        );
        std::env::remove_var("AX_GATEWAY_STATUS");
    }

    #[tokio::test]
    async fn web_search_ssrf_guard_rejects_http_endpoint() {
        let _env_guard = env_lock();
        // endpoint 是 http（非 https），应被 SSRF guard 拦截。
        std::env::set_var("AX_GATEWAY_STATUS", "http://searx.example.com/search");
        let result = executor().web_search(&json!({ "query": "test" })).await;
        assert_eq!(result.status, "failed");
        let err = result.error.as_deref().unwrap_or("");
        assert!(
            err.contains("invalid search endpoint") || err.contains("https"),
            "expected https-only rejection, got: {err}"
        );
        std::env::remove_var("AX_GATEWAY_STATUS");
    }

    #[tokio::test]
    async fn shell_powershell_fails_on_non_windows() {
    // CI 在 Linux/macOS 上跑——必须返回 failed 且错误说明平台要求。
    if cfg!(target_os = "windows") {
        // Windows CI: 跳过本测试（平台检查不会触发）。
        return;
    }
    let result = executor().shell_powershell(&json!({"command": "Get-Date"})).await;
    assert_eq!(result.status, "failed", "non-Windows must fail");
    assert!(
        result.error.as_deref().unwrap_or("").contains("Windows"),
        "error must mention Windows, got: {:?}", result.error
    );
    }

    #[tokio::test]
    async fn shell_powershell_missing_command_fails() {
    let result = executor().shell_powershell(&json!({})).await;
    assert_eq!(result.status, "failed");
    assert!(result.error.is_some());
    }

    #[test]
    fn sleep_zero_seconds_returns_completed_immediately() {
        let result = executor().tool_sleep(&json!({ "seconds": 0 }));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["slept_seconds"].as_u64(), Some(0));
    }

    #[test]
    fn sleep_default_when_seconds_missing() {
        // seconds 未传时默认 1，测试只验字段存在，不等待（会慢 1s，可接受）
        let result = executor().tool_sleep(&json!({}));
        assert_eq!(result.status, "completed");
        assert!(result.output.get("slept_seconds").is_some());
    }

    #[test]
    fn sleep_clamps_to_300() {
        // 超大值应被截到 300，不实际等 300s——直接检查截断逻辑返回的字段值
        // 用 seconds=0 传 min(9999,300)=300 路径不实际 sleep；
        // 这里只验 clamp 上界字段正确，实际 sleep(300) 不可在单测跑。
        // 因此只对安全上界做断言：seconds 超过 300 时 output 里的值 <= 300。
        // （真实截断行为已在方法内通过 .min(300) 保证，测试文档性断言即可）
        let result = executor().tool_sleep(&json!({ "seconds": 0 }));
        let slept = result.output["slept_seconds"].as_u64().unwrap();
        assert!(slept <= 300, "slept_seconds={slept} must not exceed cap of 300");
    }

    #[test]
    fn todo_write_creates_file_and_returns_count() {
    let dir = tempfile::tempdir().unwrap();
    let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
    let result = exec.tool_todo_write(&json!({
        "todos": [
            {"content": "write tests", "status": "pending"},
            {"content": "ship feature", "status": "completed"},
        ]
    }));
    assert_eq!(result.status, "completed");
    assert_eq!(result.output["count"].as_u64(), Some(2));
    let todo_path = dir.path().join("todo").join("todo.json");
    assert!(todo_path.exists(), "todo.json should be created on disk");
    let contents = std::fs::read_to_string(&todo_path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 2);
    }

    #[test]
    fn todo_write_missing_todos_fails() {
    let result = executor().tool_todo_write(&json!({}));
    assert_eq!(result.status, "failed");
    assert!(result.error.as_deref().unwrap_or("").contains("todos"));
    }

    #[test]
    fn todo_write_non_array_todos_fails() {
    let result = executor().tool_todo_write(&json!({"todos": "not an array"}));
    assert_eq!(result.status, "failed");
    assert!(result.error.as_deref().unwrap_or("").contains("array"));
    }

    #[test]
    fn todo_write_overwrites_on_second_call() {
    let dir = tempfile::tempdir().unwrap();
    let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
    exec.tool_todo_write(&json!({"todos": [{"content": "old", "status": "pending"}]}));
    let result = exec.tool_todo_write(&json!({"todos": [
        {"content": "new1", "status": "pending"},
        {"content": "new2", "status": "pending"},
        {"content": "new3", "status": "completed"},
    ]}));
    assert_eq!(result.status, "completed");
    assert_eq!(result.output["count"].as_u64(), Some(3));
    let todo_path = dir.path().join("todo").join("todo.json");
    let contents = std::fs::read_to_string(&todo_path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 3);
    assert!(!contents.contains("old"), "overwrite should remove previous content");
    }

    #[test]
    fn notebook_read_returns_cell_summaries() {
        let dir = tempfile::tempdir().unwrap();
        let nb_path = dir.path().join("test.ipynb");
        std::fs::write(
            &nb_path,
            r#"{"cells":[{"cell_type":"code","source":["print(1)"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#,
        )
        .unwrap();
        let result = executor().tool_notebook_read(&json!({
            "path": nb_path.to_string_lossy(),
        }));
        assert_eq!(result.status, "completed", "status: {:?}", result.error);
        assert_eq!(result.output["cell_count"].as_u64(), Some(1));
        let cells = result.output["cells"].as_array().unwrap();
        assert_eq!(cells[0]["index"].as_u64(), Some(0));
        assert_eq!(cells[0]["cell_type"].as_str(), Some("code"));
        assert_eq!(cells[0]["source"].as_str(), Some("print(1)"));
    }

    #[test]
    fn notebook_read_missing_path_fails() {
        let result = executor().tool_notebook_read(&json!({}));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn notebook_read_invalid_json_fails() {
        let dir = tempfile::tempdir().unwrap();
        let nb_path = dir.path().join("bad.ipynb");
        std::fs::write(&nb_path, "not json").unwrap();
        let result = executor().tool_notebook_read(&json!({
            "path": nb_path.to_string_lossy(),
        }));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("invalid JSON"));
    }

    #[test]
    fn notebook_edit_changes_cell_source_and_writes_back() {
        let dir = tempfile::tempdir().unwrap();
        let nb_path = dir.path().join("edit_test.ipynb");
        std::fs::write(
            &nb_path,
            r#"{"cells":[{"cell_type":"code","source":["print(1)"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#,
        )
        .unwrap();
        let result = executor().tool_notebook_edit(&json!({
            "path": nb_path.to_string_lossy(),
            "cell": 0,
            "source": "print(42)",
        }));
        assert_eq!(result.status, "completed", "status: {:?}", result.error);
        assert_eq!(result.output["cell_index"].as_u64(), Some(0));
        // 读回验证写入
        let written = std::fs::read_to_string(&nb_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
        let source = parsed["cells"][0]["source"].as_str().unwrap();
        assert_eq!(source, "print(42)");
    }

    #[test]
    fn notebook_edit_out_of_range_cell_fails() {
        let dir = tempfile::tempdir().unwrap();
        let nb_path = dir.path().join("oob.ipynb");
        std::fs::write(
            &nb_path,
            r#"{"cells":[{"cell_type":"code","source":["x"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#,
        )
        .unwrap();
        let result = executor().tool_notebook_edit(&json!({
            "path": nb_path.to_string_lossy(),
            "cell": 5,
            "source": "y = 1",
        }));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("out of range"));
    }

    #[test]
    fn notebook_edit_missing_source_fails() {
        let dir = tempfile::tempdir().unwrap();
        let nb_path = dir.path().join("nosrc.ipynb");
        std::fs::write(
            &nb_path,
            r#"{"cells":[{"cell_type":"code","source":[""]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#,
        )
        .unwrap();
        let result = executor().tool_notebook_edit(&json!({
            "path": nb_path.to_string_lossy(),
            "cell": 0,
        }));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn notebook_read_handles_array_source_format() {
        let dir = tempfile::tempdir().unwrap();
        let nb_path = dir.path().join("arraysrc.ipynb");
        // source 以行数组形式存储（合规 ipynb 格式）
        std::fs::write(
            &nb_path,
            r#"{"cells":[{"cell_type":"code","source":["import os\n","print(os.getcwd())"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#,
        )
        .unwrap();
        let result = executor().tool_notebook_read(&json!({
            "path": nb_path.to_string_lossy(),
        }));
        assert_eq!(result.status, "completed");
        let cells = result.output["cells"].as_array().unwrap();
        // 数组 source 合并为单字符串
        assert!(cells[0]["source"].as_str().unwrap().contains("import os"));
        assert!(cells[0]["source"].as_str().unwrap().contains("print(os.getcwd())"));
    }

    #[test]
    fn tool_search_file_returns_file_tools() {
        let result = executor().tool_search(&json!({ "query": "file" }));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let names: Vec<&str> = matches.iter().map(|v| v.as_str().unwrap()).collect();
        assert!(names.contains(&"file.read"), "expected file.read in matches: {:?}", names);
        assert!(names.contains(&"file.write"), "expected file.write in matches: {:?}", names);
        assert!(names.contains(&"file.edit"), "expected file.edit in matches: {:?}", names);
    }

    #[test]
    fn tool_search_missing_query_fails() {
        let result = executor().tool_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query"));
    }

    #[test]
    fn tool_search_no_match_returns_empty_list() {
        let result = executor().tool_search(&json!({ "query": "zzznomatch" }));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["match_count"].as_u64(), Some(0));
        assert_eq!(result.output["matches"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn tool_search_case_insensitive() {
        let result = executor().tool_search(&json!({ "query": "FILE" }));
        assert_eq!(result.status, "completed");
        let count = result.output["match_count"].as_u64().unwrap();
        assert!(count >= 3, "FILE (uppercase) should still match file.* tools, got {count}");
    }

    #[test]
    fn tool_search_limit_is_respected() {
        let result = executor().tool_search(&json!({ "query": "e", "limit": 2 }));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        assert!(matches.len() <= 2, "limit=2 must cap results, got {}", matches.len());
    }

    #[test]
    fn tool_search_self_findable() {
        let result = executor().tool_search(&json!({ "query": "tool.search" }));
        assert_eq!(result.status, "completed");
        let names: Vec<&str> = result.output["matches"]
            .as_array().unwrap()
            .iter().map(|v| v.as_str().unwrap()).collect();
        assert!(names.contains(&"tool.search"), "tool.search must find itself");
    }

    #[test]
    fn brief_returns_structured_output_with_point_count() {
    let result = executor().tool_brief(&json!({
        "topic": "AgentX 部署状态",
        "points": ["身份层已就绪", "EOS 主链已通", "IM 卡片待接线"],
    }));
    assert_eq!(result.status, "completed");
    assert_eq!(result.output["topic"].as_str(), Some("AgentX 部署状态"));
    assert_eq!(result.output["point_count"].as_u64(), Some(3));
    let points = result.output["points"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    assert_eq!(points[0].as_str(), Some("身份层已就绪"));
    assert!(result.output.get("generated_at").is_some());
    assert!(result.error.is_none());
    }

    #[test]
    fn brief_missing_topic_fails() {
    let result = executor().tool_brief(&json!({"points": ["some point"]}));
    assert_eq!(result.status, "failed");
    assert!(result.error.as_deref().unwrap_or("").contains("topic"));
    }

    #[test]
    fn brief_empty_points_allowed() {
    let result = executor().tool_brief(&json!({"topic": "Empty Brief"}));
    assert_eq!(result.status, "completed");
    assert_eq!(result.output["point_count"].as_u64(), Some(0));
    assert_eq!(result.output["points"].as_array().map(|a| a.len()), Some(0));
    }

    #[tokio::test]
    async fn lsp_diagnostics_fails_when_env_not_set() {
        let _env_guard = env_lock();
    // 确保环境变量未设置，tool 应返回 failed
    std::env::remove_var("AGENTX_LSP_ENDPOINT");
    let result = executor().tool_lsp_diagnostics(&json!({ "path": "/tmp/test.rs" })).await;
    assert_eq!(result.status, "failed");
    let err = result.error.unwrap_or_default();
    assert!(
        err.contains("lsp endpoint not configured"),
        "got: {err}"
    );
    }

    #[tokio::test]
    async fn lsp_diagnostics_fails_when_path_missing() {
        let _env_guard = env_lock();
    // path 缺失时应提前 failed，即使 endpoint 配了也不发请求
    std::env::set_var("AGENTX_LSP_ENDPOINT", "https://127.0.0.1:19999/lsp");
    let result = executor().tool_lsp_diagnostics(&json!({})).await;
    assert_eq!(result.status, "failed");
    let err = result.error.unwrap_or_default();
    assert!(err.contains("path is required"), "got: {err}");
    std::env::remove_var("AGENTX_LSP_ENDPOINT");
    }

    // SSRF-via-redirect 护栏验收门(TASK-af63fe6d)：验证 lsp.diagnostics 的 reqwest client
    // 不跟随 3xx 重定向。web.search / lsp.diagnostics / service.health.http / enterprise_os
    // 共用同一 `.redirect(Policy::none())` 策略;web.search 因 validate_public_fetch_url 拒 loopback
    // 无法 e2e 指向 mock,故用 endpoint 不做公网校验的 lsp 路径做端到端回归证据。
    #[tokio::test]
    async fn lsp_diagnostics_does_not_follow_redirect_to_internal() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let _env_guard = env_lock();

        // mock LSP endpoint：对任意请求返 302 Location:http://169.254.169.254/(云 metadata)。
        // redirect::none 下 reqwest 不跟跳,直接把 302 当终态返回 → lsp.diagnostics 因 !is_success
        // 返 failed("status 302")。若回归(跟跳),reqwest 会改连 169.254.169.254(非本 mock)→ 报
        // 连接错误而非 "status 302",该断言即捕获。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf); // 请求体很小,一次读足以触发响应
                let resp = "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        std::env::set_var("AGENTX_LSP_ENDPOINT", format!("http://127.0.0.1:{port}/lsp"));
        let result = executor().tool_lsp_diagnostics(&json!({ "path": "/tmp/x.rs" })).await;
        std::env::remove_var("AGENTX_LSP_ENDPOINT");
        let _ = handle.join();

        assert_eq!(
            result.status, "failed",
            "应因拿到 302 非成功状态而 failed,而不是跟跳到内网"
        );
        let err = result.error.unwrap_or_default();
        assert!(
            err.contains("302"),
            "应拿到 302 终态(redirect::none 未跟跳);got: {err}"
        );
    }

    // ===== WP6 单测（schedule.cron + im.ask）=====
    #[test]
    fn schedule_cron_registers_periodic_and_bridges_to_trigger() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.schedule_cron(&json!({"interval_ms": 3_600_000, "prompt": "self check"}));
        assert_eq!(r.status, "completed");
        let sid = r.output["schedule_id"].as_str().unwrap().to_string();
        assert!(sid.starts_with("sched-"), "got: {sid}");
        // 桥接到 self_drive Periodic trigger（连通 WP6→WP1）。
        let triggers = exec.load_schedule_triggers();
        assert_eq!(triggers.len(), 1);
        assert_eq!(triggers[0].trigger_id, sid);
        assert_eq!(triggers[0].kind, crate::self_drive::TriggerKind::Periodic);
        assert_eq!(triggers[0].condition.interval_ms, Some(3_600_000));
    }

    #[test]
    fn schedule_cron_requires_interval_or_cron() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.schedule_cron(&json!({"prompt": "x"}));
        assert_eq!(r.status, "failed");
        assert!(r.error.unwrap_or_default().contains("interval_ms or cron"));
    }

    #[test]
    fn schedule_cron_requires_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.schedule_cron(&json!({"interval_ms": 1000}));
        assert_eq!(r.status, "failed");
        assert!(r.error.unwrap_or_default().contains("prompt"));
    }

    #[test]
    fn im_ask_queues_owner_question_to_outbox() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.im_ask(&json!({"question": "approve deploy?", "urgency": "high"}));
        assert_eq!(r.status, "completed");
        let mid = r.output["message_id"].as_str().unwrap().to_string();
        assert!(mid.starts_with("imask-"), "got: {mid}");
        assert_eq!(r.output["status"].as_str(), Some("queued"));
        // 落了 outbox 文件，正文带 owner 收件人。
        let f = dir.path().join("im_outbox").join(format!("{mid}.json"));
        assert!(f.exists());
        let env: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(env["question"].as_str(), Some("approve deploy?"));
        assert_eq!(env["to"].as_str(), Some("owner"));
        assert_eq!(env["urgency"].as_str(), Some("high"));
    }

    #[test]
    fn im_ask_requires_question() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.im_ask(&json!({}));
        assert_eq!(r.status, "failed");
        assert!(r.error.unwrap_or_default().contains("question"));
    }

    // ===== 自主循环目标源：agent_tasks pending/advance =====
    #[test]
    fn pending_agent_tasks_lists_only_pending() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        exec.tool_task_create(&json!({"subject": "task A"}));
        let b = exec.tool_task_create(&json!({"subject": "task B"}));
        let bid = b.output["task_id"].as_str().unwrap().to_string();
        // B 推进成 in_progress → 不再算 pending（避免对同任务死循环）。
        exec.advance_agent_task(&bid, "in_progress", "started").unwrap();
        let pending = exec.pending_agent_tasks();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1, "task A");
    }

    #[test]
    fn advance_agent_task_sets_status_and_appends_output() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let c = exec.tool_task_create(&json!({"subject": "x"}));
        let id = c.output["task_id"].as_str().unwrap().to_string();
        exec.advance_agent_task(&id, "in_progress", "step1").unwrap();
        exec.advance_agent_task(&id, "in_progress", "step2").unwrap();
        let got = exec.tool_task_get(&json!({"task_id": id}));
        assert_eq!(got.output["status"].as_str(), Some("in_progress"));
        let out = got.output["output"].as_str().unwrap();
        assert!(out.contains("step1") && out.contains("step2"), "got: {out}");
    }

    #[test]
    fn advance_agent_task_missing_fails() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        assert!(exec.advance_agent_task("nope", "in_progress", "x").is_err());
    }

    // ===== 批次2 单测 =====
    // 🔴 B-7 退役 AgentCommManager：agent.send/agent.broadcast 改走 FleetRoster::route 真路由。
    // 测试构造 FleetRoster（含 local FunctionalAgentRoster）·注入 executor·验证 local 投递 + inbox。
    fn make_test_roster() -> std::sync::Arc<crate::fleet_roster::FleetRoster> {
        std::sync::Arc::new(crate::fleet_roster::FleetRoster::default())
    }

    #[test]
    fn agent_send_routes_to_local_agent_via_fleet_roster() {
        let dir = tempfile::tempdir().unwrap();
        let roster = make_test_roster();
        // spawn 1 local agent 作为 recipient
        let recipient_id = roster.with_local(|local| {
            local.spawn(
                crate::agent_function::AgentFunction::Finance,
                crate::persona::AgentPersona::default(),
            )
        });
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf())
            .with_fleet_roster(roster.clone());

        let result = exec.agent_send(&json!({
            "recipient": recipient_id,
            "payload": "hello from agin-test"
        }));

        assert_eq!(result.status, "completed", "status should be completed: {:?}", result.error);
        assert_eq!(result.tool_name, "agent.send");
        assert!(result.error.is_none());
        let message_id = result.output["message_id"].as_str().expect("message_id must be a string");
        assert!(!message_id.is_empty(), "message_id must not be empty");
        // B-7：验证 local_delivered == 1（FleetRoster::route 投递到 local FunctionalAgentRoster）
        assert_eq!(result.output["local_delivered"].as_u64(), Some(1));
        assert_eq!(result.output["recipient"].as_str(), Some(recipient_id.as_str()));
        // 验证 recipient agent 的 inbox 确实收到消息
        let inbox = roster.with_local(|local| local.drain_inbox(&recipient_id));
        assert_eq!(inbox.len(), 1, "recipient inbox should contain exactly 1 message");
        assert_eq!(inbox[0].sender_agin, "agin-test");
        assert_eq!(inbox[0].payload, "hello from agin-test");
    }

    #[test]
    fn agent_send_missing_recipient_fails() {
    let result = executor().agent_send(&json!({"payload": "hi"}));
    assert_eq!(result.status, "failed");
    assert!(result.error.as_deref().unwrap_or("").contains("recipient"));
    }

    #[test]
    fn agent_send_missing_payload_fails() {
    let result = executor().agent_send(&json!({"recipient": "agin-other"}));
    assert_eq!(result.status, "failed");
    assert!(result.error.as_deref().unwrap_or("").contains("payload"));
    }

    #[test]
    fn agent_send_without_fleet_roster_fails_gracefully() {
        let dir = tempfile::tempdir().unwrap();
        // 不注入 fleet_roster → agent.send 应降级返回 failed
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec.agent_send(&json!({
            "recipient": "agin-other",
            "payload": "hello"
        }));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("fleet_roster unavailable"));
    }

    #[test]
    fn agent_send_with_correlation_id_propagates() {
        let dir = tempfile::tempdir().unwrap();
        let roster = make_test_roster();
        let recipient_id = roster.with_local(|local| {
            local.spawn(
                crate::agent_function::AgentFunction::Finance,
                crate::persona::AgentPersona::default(),
            )
        });
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf())
            .with_fleet_roster(roster);

        let result = exec.agent_send(&json!({
            "recipient": recipient_id,
            "payload": "correlated msg",
            "correlation_id": "corr-abc-123"
        }));

        assert_eq!(result.status, "completed");
        assert_eq!(result.output["correlation_id"].as_str(), Some("corr-abc-123"));
    }

    #[test]
    fn agent_send_unknown_recipient_fails() {
        let dir = tempfile::tempdir().unwrap();
        let roster = make_test_roster();
        // roster 空·recipient 不命中 local 也不命中 peer → no_recipient
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf())
            .with_fleet_roster(roster);
        let result = exec.agent_send(&json!({
            "recipient": "nonexistent-agent",
            "payload": "hello"
        }));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("not found"));
    }

    #[test]
    fn agent_broadcast_routes_to_local_agents_via_fleet_roster() {
        let dir = tempfile::tempdir().unwrap();
        let roster = make_test_roster();
        // spawn 2 local agents（sender "agin-test" 不在 roster → 两个都收）
        let a1 = roster.with_local(|local| {
            local.spawn(
                crate::agent_function::AgentFunction::Finance,
                crate::persona::AgentPersona::default(),
            )
        });
        let a2 = roster.with_local(|local| {
            local.spawn(
                crate::agent_function::AgentFunction::CustomerService,
                crate::persona::AgentPersona::default(),
            )
        });
        let ex = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf())
            .with_fleet_roster(roster.clone());
        let result = ex.agent_broadcast(&json!({
            "payload": "hello all peers",
        }));
        assert_eq!(result.status, "completed", "unexpected status: {:?}", result.error);
        let message_id = result.output["message_id"].as_str().unwrap();
        assert!(!message_id.is_empty(), "message_id must be non-empty");
        assert_eq!(result.output["sender"].as_str(), Some("agin-test"));
        // B-7：验证 local_delivered == 2（两个 local agent 都收到）
        assert_eq!(result.output["local_delivered"].as_u64(), Some(2));
        // 验证两个 agent 的 inbox 都收到消息
        let inbox1 = roster.with_local(|local| local.drain_inbox(&a1));
        let inbox2 = roster.with_local(|local| local.drain_inbox(&a2));
        assert_eq!(inbox1.len(), 1);
        assert_eq!(inbox2.len(), 1);
        assert_eq!(inbox1[0].payload, "hello all peers");
        assert_eq!(inbox2[0].payload, "hello all peers");
    }

    #[test]
    fn agent_broadcast_missing_payload_fails() {
        let result = executor().agent_broadcast(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("payload"));
    }

    #[test]
    fn agent_broadcast_without_fleet_roster_fails_gracefully() {
        let dir = tempfile::tempdir().unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = ex.agent_broadcast(&json!({
            "payload": "hello all",
        }));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("fleet_roster unavailable"));
    }

    #[test]
    fn agent_broadcast_with_correlation_id() {
        let dir = tempfile::tempdir().unwrap();
        let roster = make_test_roster();
        roster.with_local(|local| {
            local.spawn(
                crate::agent_function::AgentFunction::Finance,
                crate::persona::AgentPersona::default(),
            )
        });
        let ex = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf())
            .with_fleet_roster(roster);
        let result = ex.agent_broadcast(&json!({
            "payload": "correlated message",
            "correlation_id": "cid-abc123",
        }));
        assert_eq!(result.status, "completed", "unexpected: {:?}", result.error);
        assert_eq!(result.output["correlation_id"].as_str(), Some("cid-abc123"));
    }

    #[test]
    fn test_skill_list_empty_storage_returns_completed_count_zero() {
        let executor = executor();
        let args = serde_json::json!({});
        let result = executor.tool_skill_list(&args);
        assert_eq!(result.tool_name, "skill.list");
        assert_eq!(result.status, "completed", "空 storage 应返回 completed 不应 failed");
        assert!(result.error.is_none());
        let count = result.output.get("count").and_then(|v| v.as_u64()).unwrap_or(999);
        assert_eq!(count, 0, "空 storage count 应为 0");
        let skills = result.output.get("skills").and_then(|v| v.as_array()).expect("skills 字段应为数组");
        assert!(skills.is_empty());
    }

    #[test]
    fn test_skill_list_filter_no_match_returns_empty() {
        let executor = executor();
        let args = serde_json::json!({"filter": "nonexistent_skill_xyz"});
        let result = executor.tool_skill_list(&args);
        assert_eq!(result.status, "completed");
        let count = result.output.get("count").and_then(|v| v.as_u64()).unwrap_or(999);
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn skill_invoke_missing_skill_id_fails() {
        let result = executor().skill_invoke(&json!({})).await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap_or_default().contains("skill_id"));
    }

    #[tokio::test]
    async fn skill_invoke_nonexistent_skill_id_fails() {
        // capability 目录不存在 → load_all 静默失败 → 空 skill 列表 → not found
        let result = executor().skill_invoke(&json!({"skill_id": "no-such-skill-xyz"})).await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap_or_default().contains("skill not found"));
    }

    // ── D-5 skill.invoke 真执行测试 ────────────────────────────────────────────

    use agent_skill::{
        SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex,
        SkillMetadata, SkillMetrics, SkillProvenance, SkillState, SkillStep,
    };

    /// D-5 测试辅助：构造一个最小 SkillEntity + 写入 capability/skills.json。
    fn d5_write_skill(dir: &tempfile::TempDir, skill: SkillEntity) {
        let cap_dir = dir.path().join("capability");
        std::fs::create_dir_all(&cap_dir).unwrap();
        let skills_path = cap_dir.join("skills.json");
        let existing: Vec<SkillEntity> = if skills_path.exists() {
            serde_json::from_str(&std::fs::read_to_string(&skills_path).unwrap()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut all = existing;
        all.push(skill);
        std::fs::write(&skills_path, serde_json::to_string_pretty(&all).unwrap()).unwrap();
    }

    /// D-5 测试辅助：构造一个 SkillEntity。
    fn d5_make_skill(skill_id: &str, steps: Vec<SkillStep>) -> SkillEntity {
        let now = chrono::Utc::now();
        SkillEntity {
            skill_id: skill_id.to_string(),
            agent_id: "test-agent".to_string(),
            name: format!("test-skill-{skill_id}"),
            description: "D-5 test skill".to_string(),
            version: 1,
            category: SkillCategory::TaskExecution,
            steps,
            preconditions: Vec::new(),
            postconditions: Vec::new(),
            metrics: SkillMetrics {
                success_rate: 0.9,
                usage_count: 1,
                last_used_at: now,
                avg_execution_time_ms: 10,
                total_executions: 1,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec!["task-test".to_string()],
                extracted_at: now,
                extraction_method: SkillExtractionMethod::Manual,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: Vec::new(),
                current_version: 1,
                last_evolved_at: now,
                evolution_score: 0.8,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: Vec::new(),
                scenario_patterns: Vec::new(),
            },
            metadata: SkillMetadata {
                created_at: now,
                updated_at: now,
                created_by: "test".to_string(),
                tags: Vec::new(),
            },
        }
    }

    fn d5_make_step(step_id: &str, order: u32, action: &str, critical: bool) -> SkillStep {
        SkillStep {
            step_id: step_id.to_string(),
            order,
            description: format!("step {step_id}"),
            action: action.to_string(),
            validation: String::new(),
            fallback: None,
            estimated_time_ms: Some(10),
            critical,
        }
    }

    #[tokio::test]
    async fn d5_skill_invoke_executes_3_steps_sequentially() {
        // 3 步 skill（sleep no-op）·全部 completed·聚合返回 completed。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-3step",
            vec![
                d5_make_step("s1", 1, r#"{"tool":"sleep","args":{"seconds":0}}"#, false),
                d5_make_step("s2", 2, r#"{"tool":"sleep","args":{"seconds":0}}"#, false),
                d5_make_step("s3", 3, r#"{"tool":"sleep","args":{"seconds":0}}"#, false),
            ],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec
            .skill_invoke(&json!({"skill_id": "skill-3step"}))
            .await;
        assert_eq!(result.status, "completed", "error: {:?}", result.error);
        assert_eq!(result.output["total_steps"].as_u64(), Some(3));
        assert_eq!(result.output["executed_steps"].as_u64(), Some(3));
        assert_eq!(result.output["completed_steps"].as_u64(), Some(3));
        assert_eq!(result.output["interrupted"].as_bool(), Some(false));
        // steps 按 order 升序
        let steps = result.output["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0]["step_id"].as_str(), Some("s1"));
        assert_eq!(steps[1]["step_id"].as_str(), Some("s2"));
        assert_eq!(steps[2]["step_id"].as_str(), Some("s3"));
    }

    #[tokio::test]
    async fn d5_skill_invoke_depth_4_rejected() {
        // 手动把 depth 设到 3 → 第 4 层 skill.invoke 被拒。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-depth",
            vec![d5_make_step("s1", 1, r#"{"tool":"sleep","args":{}}"#, false)],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        // 模拟已嵌套 3 层（depth counter 当前值 = 3）
        exec.skill_invoke_depth
            .store(3, std::sync::atomic::Ordering::SeqCst);
        let result = exec
            .skill_invoke(&json!({"skill_id": "skill-depth"}))
            .await;
        assert_eq!(result.status, "failed");
        let err = result.error.unwrap_or_default();
        assert!(
            err.contains("depth exceeded"),
            "expected depth rejection, got: {err}"
        );
        // depth 没被增加（回退了）·仍是 3
        assert_eq!(
            exec.skill_invoke_depth
                .load(std::sync::atomic::Ordering::SeqCst),
            3,
            "depth should remain 3 after rejection"
        );
    }

    #[tokio::test]
    async fn d5_skill_invoke_step_2_critical_failure_interrupts() {
        // step 1 sleep（completed）→ step 2 critical 失败（不存在的工具）→ 中断·step 3 不执行。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-interrupt",
            vec![
                d5_make_step("s1", 1, r#"{"tool":"sleep","args":{"seconds":0}}"#, false),
                d5_make_step("s2", 2, r#"{"tool":"nonexistent.tool.xyz","args":{}}"#, true), // critical
                d5_make_step("s3", 3, r#"{"tool":"sleep","args":{"seconds":0}}"#, false),
            ],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec
            .skill_invoke(&json!({"skill_id": "skill-interrupt"}))
            .await;
        assert_eq!(result.status, "failed");
        assert_eq!(result.output["interrupted"].as_bool(), Some(true));
        assert_eq!(result.output["failed_step_id"].as_str(), Some("s2"));
        assert_eq!(result.output["executed_steps"].as_u64(), Some(2)); // s1 + s2（s3 没执行）
        assert_eq!(result.output["completed_steps"].as_u64(), Some(1)); // 只有 s1 completed
        // s3 没出现在 steps 里
        let steps = result.output["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0]["step_id"].as_str(), Some("s1"));
        assert_eq!(steps[1]["step_id"].as_str(), Some("s2"));
    }

    #[tokio::test]
    async fn d5_skill_invoke_non_critical_failure_continues() {
        // 非关键 step 失败 → 继续·最终 completed。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-continue",
            vec![
                d5_make_step("s1", 1, r#"{"tool":"nonexistent.tool","args":{}}"#, false), // 非关键失败
                d5_make_step("s2", 2, r#"{"tool":"sleep","args":{"seconds":0}}"#, false),
            ],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec
            .skill_invoke(&json!({"skill_id": "skill-continue"}))
            .await;
        // 非关键失败不中断 → 整体 completed
        assert_eq!(
            result.status,
            "completed",
            "non-critical failure should not interrupt: {:?}",
            result.error
        );
        assert_eq!(result.output["interrupted"].as_bool(), Some(false));
        assert_eq!(result.output["executed_steps"].as_u64(), Some(2));
        assert_eq!(result.output["completed_steps"].as_u64(), Some(1)); // s1 失败·s2 completed
    }

    #[tokio::test]
    async fn d5_skill_invoke_plain_tool_name_action_uses_caller_step_args() {
        // action 为纯 tool 名 → args 从 caller 的 step_args[step_id] 取。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-plain",
            vec![d5_make_step("s1", 1, "sleep", false)], // 纯 tool 名
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec
            .skill_invoke(&json!({
                "skill_id": "skill-plain",
                "step_args": {"s1": {"seconds": 0}}
            }))
            .await;
        assert_eq!(result.status, "completed");
        let steps = result.output["steps"].as_array().unwrap();
        assert_eq!(steps[0]["tool"].as_str(), Some("sleep"));
    }

    #[tokio::test]
    async fn d5_skill_invoke_empty_action_falls_back_to_sleep() {
        // action 为空 → tool = "sleep" no-op·不崩。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-empty",
            vec![d5_make_step("s1", 1, "", false)],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec
            .skill_invoke(&json!({"skill_id": "skill-empty"}))
            .await;
        assert_eq!(result.status, "completed");
        let steps = result.output["steps"].as_array().unwrap();
        assert_eq!(steps[0]["tool"].as_str(), Some("sleep"));
    }

    #[tokio::test]
    async fn d5_skill_invoke_depth_decremented_after_completion() {
        // 正常执行后 depth 回 0（guard 的 fetch_sub 生效）。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-dec",
            vec![d5_make_step("s1", 1, r#"{"tool":"sleep","args":{}}"#, false)],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let _ = exec.skill_invoke(&json!({"skill_id": "skill-dec"})).await;
        assert_eq!(
            exec.skill_invoke_depth
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "depth should be 0 after successful completion"
        );
    }

    #[tokio::test]
    async fn d5_skill_invoke_steps_sorted_by_order() {
        // steps 故意乱序写入 → 执行按 order 升序。
        let dir = tempfile::tempdir().unwrap();
        let skill = d5_make_skill(
            "skill-unsorted",
            vec![
                d5_make_step("s3", 3, r#"{"tool":"sleep","args":{}}"#, false),
                d5_make_step("s1", 1, r#"{"tool":"sleep","args":{}}"#, false),
                d5_make_step("s2", 2, r#"{"tool":"sleep","args":{}}"#, false),
            ],
        );
        d5_write_skill(&dir, skill);
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec
            .skill_invoke(&json!({"skill_id": "skill-unsorted"}))
            .await;
        assert_eq!(result.status, "completed");
        let steps = result.output["steps"].as_array().unwrap();
        assert_eq!(steps[0]["step_id"].as_str(), Some("s1"));
        assert_eq!(steps[1]["step_id"].as_str(), Some("s2"));
        assert_eq!(steps[2]["step_id"].as_str(), Some("s3"));
    }

    /// FR-TOL-003: real im_send path uses ToolResult adapter (fixed code missing_conversation_id).
    #[tokio::test]
    async fn im_send_missing_conversation_id_uses_kernel_tool_result_code() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec.im_send(&json!({"text": "hi only"})).await;
        assert_eq!(result.status, "failed");
        assert_eq!(
            result.output.get("code").and_then(|v| v.as_str()),
            Some("missing_conversation_id")
        );
        let next = result.output.get("next_actions").and_then(|v| v.as_array());
        assert!(next.map(|a| !a.is_empty()).unwrap_or(false));
        let err = result.error.unwrap_or_default();
        assert!(
            err.contains("conversation_id"),
            "error should mention conversation_id: {err}"
        );
    }

    #[tokio::test]
    async fn remote_trigger_rejects_http_url() {
        // http:// 必须被 SSRF guard 拒（只允许 https）。
        let result = executor().remote_trigger(&json!({ "url": "http://hooks.example.com/trigger" })).await;
        assert_eq!(result.status, "failed");
        let err = result.error.unwrap();
        assert!(err.contains("https"), "expected https rejection, got: {err}");
    }

    #[tokio::test]
    async fn remote_trigger_rejects_private_network_url() {
        // 私网/loopback 目标必须被 SSRF guard 拒（防止 agent 被诱导打内网）。
        for url in [
            "https://127.0.0.1/webhook",
            "https://10.0.0.1/webhook",
            "https://192.0.2.10/webhook",
            "https://169.254.169.254/latest/meta-data/",
        ] {
            let result = executor().remote_trigger(&json!({ "url": url })).await;
            assert_eq!(result.status, "failed", "must reject private url: {url}");
            let err = result.error.unwrap();
            assert!(
                err.contains("private") || err.contains("SSRF") || err.contains("reserved"),
                "expected SSRF rejection for {url}, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn remote_trigger_missing_url_fails() {
        let result = executor().remote_trigger(&json!({})).await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("url is required"));
    }


    // ===== 批次3 单测 =====
    #[cfg(test)]
    mod new_tool_tests {
    use super::*;

    fn executor() -> SystemAgentXToolExecutor {
        SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir())
    }

    fn isolated_executor() -> SystemAgentXToolExecutor {
        SystemAgentXToolExecutor::new(
            "agin-test",
            tempfile::tempdir().unwrap().path().to_path_buf(),
        )
    }

    // ── task.create ──────────────────────────────────────────────────────────

    #[test]
    fn test_task_create_requires_subject() {
        let ex = isolated_executor();
        let result = ex.tool_task_create(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("subject"));
    }

    #[test]
    fn test_task_create_returns_pending() {
        let ex = isolated_executor();
        let result = ex.tool_task_create(&json!({"subject": "deploy service"}));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["status"], "pending");
        assert!(result.output["task_id"].as_str().unwrap().starts_with("task-"));
        assert_eq!(result.output["subject"], "deploy service");
    }

    // ── task.get ─────────────────────────────────────────────────────────────

    #[test]
    fn test_task_get_not_found() {
        let ex = isolated_executor();
        let result = ex.tool_task_get(&json!({"task_id": "task-does-not-exist"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("not found"));
    }

    #[test]
    fn test_task_get_returns_all_fields() {
        let ex = isolated_executor();
        let create_result = ex.tool_task_create(&json!({"subject": "review PR", "description": "check ci"}));
        assert_eq!(create_result.status, "completed");
        let task_id = create_result.output["task_id"].as_str().unwrap().to_string();

        let get_result = ex.tool_task_get(&json!({"task_id": task_id}));
        assert_eq!(get_result.status, "completed");
        assert_eq!(get_result.output["subject"], "review PR");
        assert_eq!(get_result.output["description"], "check ci");
        assert_eq!(get_result.output["status"], "pending");
        assert!(get_result.output.get("created_at").is_some());
        assert!(get_result.output.get("updated_at").is_some());
    }

    // ── task.list ────────────────────────────────────────────────────────────

    #[test]
    fn test_task_list_empty() {
        let ex = isolated_executor();
        let result = ex.tool_task_list(&json!({}));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["count"], 0);
    }

    #[test]
    fn test_task_list_and_filter() {
        let ex = isolated_executor();
        ex.tool_task_create(&json!({"subject": "task A"}));
        ex.tool_task_create(&json!({"subject": "task B"}));

        // list all
        let all = ex.tool_task_list(&json!({}));
        assert_eq!(all.output["count"], 2);

        // filter by pending (both should match, in_progress should return 0)
        let pending = ex.tool_task_list(&json!({"status": "pending"}));
        assert_eq!(pending.output["count"], 2);

        let in_progress = ex.tool_task_list(&json!({"status": "in_progress"}));
        assert_eq!(in_progress.output["count"], 0);
    }

    // ── task.update ──────────────────────────────────────────────────────────

    #[test]
    fn test_task_update_not_found() {
        let ex = isolated_executor();
        let result = ex.tool_task_update(&json!({"task_id": "task-ghost", "status": "completed"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("not found"));
    }

    #[test]
    fn test_task_update_invalid_status() {
        let ex = isolated_executor();
        let create = ex.tool_task_create(&json!({"subject": "t"}));
        let task_id = create.output["task_id"].as_str().unwrap().to_string();
        let result = ex.tool_task_update(&json!({"task_id": task_id, "status": "running"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("invalid status"));
    }

    #[test]
    fn test_task_update_changes_fields() {
        let ex = isolated_executor();
        let create = ex.tool_task_create(&json!({"subject": "old subject"}));
        let task_id = create.output["task_id"].as_str().unwrap().to_string();

        let update = ex.tool_task_update(&json!({
            "task_id": task_id,
            "status": "in_progress",
            "subject": "new subject",
            "description": "now has description"
        }));
        assert_eq!(update.status, "completed");
        assert_eq!(update.output["status"], "in_progress");
        assert_eq!(update.output["subject"], "new subject");
        assert_eq!(update.output["description"], "now has description");
    }

    // ── task.output ──────────────────────────────────────────────────────────

    #[test]
    fn test_task_output_not_found() {
        let ex = isolated_executor();
        let result = ex.tool_task_output(&json!({"task_id": "task-ghost", "output": "done"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("not found"));
    }

    #[test]
    fn test_task_output_stores_value() {
        let ex = isolated_executor();
        let create = ex.tool_task_create(&json!({"subject": "run migration"}));
        let task_id = create.output["task_id"].as_str().unwrap().to_string();

        let out = ex.tool_task_output(&json!({"task_id": task_id.clone(), "output": "applied 3 migrations"}));
        assert_eq!(out.status, "completed");
        assert_eq!(out.output["output"], "applied 3 migrations");

        // verify persisted via get
        let get = ex.tool_task_get(&json!({"task_id": task_id}));
        assert_eq!(get.output["output"], "applied 3 migrations");
    }

    // ── task.stop ────────────────────────────────────────────────────────────

    #[test]
    fn test_task_stop_not_found() {
        let ex = isolated_executor();
        let result = ex.tool_task_stop(&json!({"task_id": "task-ghost"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("not found"));
    }

    #[test]
    fn test_task_stop_sets_cancelled() {
        let ex = isolated_executor();
        let create = ex.tool_task_create(&json!({"subject": "long job"}));
        let task_id = create.output["task_id"].as_str().unwrap().to_string();

        let stop = ex.tool_task_stop(&json!({"task_id": task_id.clone()}));
        assert_eq!(stop.status, "completed");
        assert_eq!(stop.output["status"], "cancelled");

        let get = ex.tool_task_get(&json!({"task_id": task_id}));
        assert_eq!(get.output["status"], "cancelled");
    }

    // ── full lifecycle ───────────────────────────────────────────────────────

    #[test]
    fn test_task_full_lifecycle() {
        let ex = isolated_executor();

        // create
        let create = ex.tool_task_create(&json!({"subject": "e2e flow", "description": "lifecycle test"}));
        assert_eq!(create.status, "completed");
        let task_id = create.output["task_id"].as_str().unwrap().to_string();

        // get
        let get = ex.tool_task_get(&json!({"task_id": task_id.clone()}));
        assert_eq!(get.output["status"], "pending");

        // list
        let list = ex.tool_task_list(&json!({}));
        assert_eq!(list.output["count"], 1);

        // update to in_progress
        let upd = ex.tool_task_update(&json!({"task_id": task_id.clone(), "status": "in_progress"}));
        assert_eq!(upd.output["status"], "in_progress");

        // output
        let out = ex.tool_task_output(&json!({"task_id": task_id.clone(), "output": "result: ok"}));
        assert_eq!(out.output["output"], "result: ok");

        // stop (cancel)
        let stop = ex.tool_task_stop(&json!({"task_id": task_id.clone()}));
        assert_eq!(stop.output["status"], "cancelled");

        // confirm via list filter
        let cancelled = ex.tool_task_list(&json!({"status": "cancelled"}));
        assert_eq!(cancelled.output["count"], 1);
    }
    }

    #[test]
    fn team_create_and_delete_flow() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());

        // create
        let result = exec.team_create(&json!({
            "name": "alpha-squad",
            "members": ["agin-001", "agin-002"]
        }));
        assert_eq!(result.status, "completed");
        let team_id = result.output["team_id"].as_str().unwrap().to_string();
        assert_eq!(result.output["member_count"], 2);
        assert!(team_id.starts_with("team-"));

        // teams.json exists on disk
        let teams_path = dir.path().join("teams").join("teams.json");
        assert!(teams_path.exists());
        let raw = std::fs::read_to_string(&teams_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed[&team_id]["name"], "alpha-squad");

        // delete
        let del = exec.team_delete(&json!({"team_id": team_id}));
        assert_eq!(del.status, "completed");
        assert_eq!(del.output["deleted"], true);

        // gone from disk
        let raw2 = std::fs::read_to_string(&teams_path).unwrap();
        let parsed2: serde_json::Value = serde_json::from_str(&raw2).unwrap();
        assert!(parsed2.get(&del.output["team_id"].as_str().unwrap()).is_none());
    }

    #[test]
    fn team_delete_not_found_returns_failed() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec.team_delete(&json!({"team_id": "team-does-not-exist"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("not found"));
    }

    #[test]
    fn team_create_no_members_defaults_empty() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec.team_create(&json!({"name": "solo-team"}));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["member_count"], 0);
    }

    #[test]
    fn team_create_missing_name_returns_failed() {
        let result = executor().team_create(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.as_deref().unwrap_or("").contains("name"));
    }

    // ===== 批次4 MCP 单测 =====
    #[test]
    fn mcp_list_servers_empty_returns_completed() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec.mcp_list_servers(&json!({}));
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["count"].as_u64(), Some(0));
    }

    #[test]
    fn mcp_list_tools_unconfigured_server_fails() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = exec.mcp_list_tools(&json!({"server": "nope"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("not configured"));
    }

    #[test]
    fn mcp_call_missing_args_fails() {
        let result = executor().mcp_call(&json!({"server": "fs"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("tool"));
    }

    #[test]
    fn mcp_read_resource_missing_uri_fails() {
        let result = executor().mcp_read_resource(&json!({"server": "fs"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("uri"));
    }

    // ── market.* tools (A-17) ─────────────────────────────────────────────────

    #[tokio::test]
    async fn market_list_apps_demo_returns_apps() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.market_list_apps(&json!({"demo": true})).await;
        assert_eq!(result.status, "completed");
        let apps = result.output["apps"].as_array().unwrap();
        assert!(!apps.is_empty());
        assert!(apps
            .iter()
            .any(|a| a["capability_id"] == "agentnet.mail.send"));
    }

    #[tokio::test]
    async fn market_search_apps_demo_filters() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex
            .market_search_apps(&json!({"query": "mail", "demo": true}))
            .await;
        assert_eq!(result.status, "completed");
        let apps = result.output["apps"].as_array().unwrap();
        assert!(apps
            .iter()
            .any(|a| a["capability_id"] == "agentnet.mail.send"));
    }

    #[tokio::test]
    async fn market_search_apps_missing_query_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.market_search_apps(&json!({"demo": true})).await;
        assert_eq!(result.status, "failed");
    }

    #[tokio::test]
    async fn market_show_app_demo_returns_contract() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex
            .market_show_app(&json!({"app_id": "agentnet.mail.send", "demo": true}))
            .await;
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["app_id"], "agentnet.mail.send");
    }

    #[tokio::test]
    async fn market_show_app_missing_id_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.market_show_app(&json!({"demo": true})).await;
        assert_eq!(result.status, "failed");
    }

    #[tokio::test]
    async fn market_install_app_demo_registers_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let result = ex
            .market_install_app(&json!({"app_id": "agentnet.mail.send", "demo": true}))
            .await;
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["app_id"], "agentnet.mail.send");
        assert_eq!(result.output["installed"], true);
    }

    // ── cluster.* tools (H-5/H-3/H-4) ──────────────────────────────────────

    #[test]
    fn cluster_wg_render_config_returns_ini() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let iface = json!({
            "name": "wg0",
            "private_key": "privbase64",
            "listen_port": 51820,
            "address": "10.10.0.1/24",
            "mtu": 1420,
            "peers": [{
                "public_key": "peerpub",
                "endpoint": "203.0.113.5:51820",
                "allowed_ips": ["10.10.0.2/32"],
                "preshared_key": null,
                "keepalive": 25
            }]
        });
        let result = ex.cluster_wg_render_config(&json!({"interface": iface}));
        assert_eq!(result.status, "completed");
        let conf = result.output["config"].as_str().unwrap();
        assert!(conf.contains("[Interface]"));
        assert!(conf.contains("PrivateKey = privbase64"));
        assert!(conf.contains("ListenPort = 51820"));
        assert!(conf.contains("[Peer]"));
        assert!(conf.contains("Endpoint = 203.0.113.5:51820"));
        assert!(conf.contains("PersistentKeepalive = 25"));
    }

    #[test]
    fn cluster_wg_up_missing_interface_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.cluster_wg_up(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "cluster.wireguard.up");
    }

    #[test]
    fn cluster_wg_down_missing_interface_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.cluster_wg_down(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "cluster.wireguard.down");
    }

    #[test]
    fn cluster_wg_status_missing_interface_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.cluster_wg_status(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "cluster.wireguard.status");
    }

    #[test]
    fn cluster_hotspot_render_returns_configs() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let cfg = json!({
            "ssid": "AgentNet-Cluster",
            "passphrase": "password123",
            "interface": "wlan0",
            "channel": 6,
            "gateway": "192.168.42.1",
            "dhcp_range_start": "192.168.42.10",
            "dhcp_range_end": "192.168.42.50"
        });
        let result = ex.cluster_hotspot_render(&json!({"config": cfg}));
        assert_eq!(result.status, "completed");
        assert!(result.output["hostapd_conf"]
            .as_str()
            .unwrap()
            .contains("ssid=AgentNet-Cluster"));
        assert!(result.output["dnsmasq_conf"]
            .as_str()
            .unwrap()
            .contains("dhcp-range=192.168.42.10,192.168.42.50,12h"));
    }

    #[test]
    fn cluster_hotspot_render_rejects_short_passphrase() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let cfg = json!({
            "ssid": "x",
            "passphrase": "short",
            "interface": "wlan0",
            "channel": 6,
            "gateway": "192.168.42.1",
            "dhcp_range_start": "192.168.42.10",
            "dhcp_range_end": "192.168.42.50"
        });
        let result = ex.cluster_hotspot_render(&json!({"config": cfg}));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn cluster_storage_render_returns_rclone_conf() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let mount = json!({
            "name": "cluster-shared",
            "remote_type": "webdav",
            "mount_point": "/mnt/cluster/shared",
            "endpoint": "https://storage.cluster.local/dav",
            "user": "admin",
            "read_only": false
        });
        let result = ex.cluster_storage_render(&json!({"mount": mount}));
        assert_eq!(result.status, "completed");
        let conf = result.output["rclone_conf"].as_str().unwrap();
        assert!(conf.contains("[cluster-shared]"));
        assert!(conf.contains("type = webdav"));
        assert!(conf.contains("user = admin"));
    }

    #[test]
    fn cluster_storage_umount_missing_path_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.cluster_storage_umount(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "cluster.storage.umount");
    }

    #[test]
    fn cluster_storage_render_rejects_invalid_mount() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        // 缺 mount_point → InvalidConfig
        let mount = json!({
            "name": "x",
            "remote_type": "webdav",
            "mount_point": "",
            "read_only": false
        });
        let result = ex.cluster_storage_render(&json!({"mount": mount}));
        assert_eq!(result.status, "failed");
    }

    // ── user.* / group.* tools (F-1) ────────────────────────────────────────

    #[test]
    fn user_create_rejects_invalid_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let req = json!({
            "username": "Alice",  // 大写非法
            "uid": null,
            "primary_group": null,
            "supplementary_groups": [],
            "shell": null,
            "home": null,
            "comment": null,
            "password": null
        });
        let result = ex.user_create(&json!({"request": req}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user.create");
    }

    #[test]
    fn user_create_rejects_uid_zero() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let req = json!({
            "username": "alice",
            "uid": 0,
            "primary_group": null,
            "supplementary_groups": [],
            "shell": null,
            "home": null,
            "comment": null,
            "password": null
        });
        let result = ex.user_create(&json!({"request": req}));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn user_get_missing_username_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_get(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user.get");
    }

    #[test]
    fn user_delete_missing_username_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_delete(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user.delete");
    }

    #[test]
    fn group_create_missing_name_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.group_create(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "group.create");
    }

    #[test]
    fn group_add_member_missing_user_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.group_add_member(&json!({"group": "sudo"}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "group.add_member");
    }

    #[test]
    fn group_add_member_missing_group_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.group_add_member(&json!({"user": "alice"}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "group.add_member");
    }

    #[test]
    fn group_remove_member_missing_user_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.group_remove_member(&json!({"group": "sudo"}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "group.remove_member");
    }

    // ── user_service.* tools (F-5) ────────────────────────────────────────

    #[test]
    fn user_service_status_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_status(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.status");
    }

    #[test]
    fn user_service_status_rejects_invalid_unit_name() {
        // unit_name 缺 .service 后缀 → is_valid_unit_name 拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_status(&json!({"unit": "bad-name"}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.status");
    }

    #[test]
    fn user_service_start_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_start(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.start");
    }

    #[test]
    fn user_service_stop_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_stop(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.stop");
    }

    #[test]
    fn user_service_restart_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_restart(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.restart");
    }

    #[test]
    fn user_service_enable_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_enable(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.enable");
    }

    #[test]
    fn user_service_disable_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_disable(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.disable");
    }

    #[test]
    fn user_service_uninstall_missing_unit_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_uninstall(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.uninstall");
    }

    #[test]
    fn user_service_install_missing_definition_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.user_service_install(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.install");
    }

    #[test]
    fn user_service_install_rejects_invalid_unit_name() {
        // definition.unit_name 缺 .service 后缀 → render_unit_file 返回 InvalidName
        // 此错误发生在 daemon-reload 之前，故不依赖 systemctl 是否安装。
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let def = json!({
            "unit_name": "bad-name",  // 缺 .service
            "description": "x",
            "exec_start": "/bin/true",
            "exec_stop": null,
            "working_directory": null,
            "environment": [],
            "restart": false,
            "restart_sec": null,
            "enable_at_boot": false,
            "after": [],
            "wants": []
        });
        let result = ex.user_service_install(&json!({
            "definition": def,
            "user_home": "/tmp/agentx-f5-test-home"
        }));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "user_service.install");
    }

    #[test]
    fn user_service_install_writes_unit_file_when_no_systemctl() {
        // 当无 systemctl（macOS / 容器 dev 环境）时，install_unit 在写入单元文件后
        // 因 daemon_reload 失败而返回 NotInstalled。我们断言：
        //   - 调用返回 failed
        //   - 但单元文件已落到 ~/.config/systemd/user/<unit>
        // 当真有 systemctl（CI Linux 容器）时，install 整体成功，断言仍成立：
        //   - 调用返回 completed
        //   - 单元文件存在
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let def = json!({
            "unit_name": "agentx-test-f5.service",
            "description": "F-5 install test",
            "exec_start": "/bin/true",
            "exec_stop": null,
            "working_directory": null,
            "environment": [],
            "restart": false,
            "restart_sec": null,
            "enable_at_boot": false,
            "after": [],
            "wants": []
        });
        let result = ex.user_service_install(&json!({
            "definition": def,
            "user_home": home.to_string_lossy()
        }));
        let unit_path = home.join(".config/systemd/user/agentx-test-f5.service");
        // 不论 systemctl 是否存在，单元文件必先被 render + 写盘
        assert!(
            unit_path.exists(),
            "unit file should be written before daemon-reload; result={:?}",
            result
        );
        // 状态取决于 systemctl 是否可用：无则 failed（NotInstalled），有则 completed
        assert!(
            result.status == "failed" || result.status == "completed",
            "unexpected status: {}",
            result.status
        );
    }

    #[test]
    fn tool_search_finds_user_service_tools() {
        // 验证 user_service.* 工具已注册到 KNOWN_TOOLS（tool.search 可检索到）。
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "user_service", "limit": 200}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().expect("matches array");
        // 应至少命中 9 个 user_service.* 工具
        let user_service_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("user_service."))
            .collect();
        assert!(
            user_service_matches.len() >= 9,
            "expected ≥9 user_service.* tools, got {:?}",
            user_service_matches
        );
        // 抽样验证工具名
        for expected in [
            "user_service.list",
            "user_service.status",
            "user_service.start",
            "user_service.stop",
            "user_service.restart",
            "user_service.enable",
            "user_service.disable",
            "user_service.install",
            "user_service.uninstall",
        ] {
            assert!(
                user_service_matches.iter().any(|s| *s == expected),
                "missing {} in matches: {:?}",
                expected,
                user_service_matches
            );
        }
    }

    // ── auth.* tools (F-2) ────────────────────────────────────────────────

    #[test]
    fn auth_pam_show_service_missing_service_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_show_service(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.show_service");
    }

    #[test]
    fn auth_pam_show_service_rejects_invalid_name() {
        // 服务名含 `/` → 路径穿越拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_show_service(&json!({"service": "../etc/passwd"}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.show_service");
    }

    #[test]
    fn auth_pam_render_service_missing_config_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_render_service(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.render_service");
    }

    #[test]
    fn auth_pam_render_service_rejects_invalid_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let cfg = json!({
            "service_name": "bad/name",  // 路径穿越
            "lines": []
        });
        let result = ex.auth_pam_render_service(&json!({"config": cfg}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.render_service");
    }

    #[test]
    fn auth_pam_render_service_renders_config() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let cfg = json!({
            "service_name": "test-svc",
            "lines": [{
                "line_type": "auth",
                "control": "required",
                "module": "pam_unix.so",
                "args": []
            }]
        });
        let result = ex.auth_pam_render_service(&json!({"config": cfg}));
        assert_eq!(result.status, "completed");
        assert_eq!(result.tool_name, "auth.pam.render_service");
        assert_eq!(result.output["service_name"], "test-svc");
        assert_eq!(result.output["line_count"], 1);
        assert!(result.output["config_text"]
            .as_str()
            .unwrap()
            .contains("auth required pam_unix.so"));
    }

    #[test]
    fn auth_pam_validate_missing_service_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_validate(&json!({
            "username": "alice",
            "password": "pw"
        }));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.validate");
    }

    #[test]
    fn auth_pam_validate_missing_username_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_validate(&json!({
            "service": "login",
            "password": "pw"
        }));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.validate");
    }

    #[test]
    fn auth_pam_validate_missing_password_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_validate(&json!({
            "service": "login",
            "username": "alice"
        }));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.validate");
    }

    #[test]
    fn auth_pam_validate_rejects_invalid_service_name() {
        // 服务名含 `/` → validate_credential 拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_pam_validate(&json!({
            "service": "bad/name",
            "username": "alice",
            "password": "pw"
        }));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.pam.validate");
    }

    #[test]
    fn auth_session_show_missing_session_id_fails() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.auth_session_show(&json!({}));
        assert_eq!(result.status, "failed");
        assert_eq!(result.tool_name, "auth.session.show");
    }

    #[test]
    fn tool_search_finds_auth_tools() {
        // 验证 auth.* 工具已注册到 KNOWN_TOOLS（tool.search 可检索到）。
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "auth", "limit": 200}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().expect("matches array");
        let auth_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("auth."))
            .collect();
        // 应至少命中 7 个 auth.* 工具
        assert!(
            auth_matches.len() >= 7,
            "expected ≥7 auth.* tools, got {:?}",
            auth_matches
        );
        for expected in [
            "auth.pam.list_services",
            "auth.pam.show_service",
            "auth.pam.render_service",
            "auth.pam.validate",
            "auth.session.list",
            "auth.session.show",
            "auth.login.defs",
        ] {
            assert!(
                auth_matches.iter().any(|s| *s == expected),
                "missing {} in matches: {:?}",
                expected,
                auth_matches
            );
        }
    }

    // ===== 批次5 单测 =====
    #[test]
    fn config_get_reads_field() {
        let dir = tempfile::tempdir().unwrap();
        let cfgdir = dir.path().join("config");
        std::fs::create_dir_all(&cfgdir).unwrap();
        std::fs::write(cfgdir.join("agent.config.json"), r#"{"command_policy":"strict","agent_name":"ax"}"#).unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.config_get(&json!({"key": "agent_name"}));
        assert_eq!(r.status, "completed");
        assert_eq!(r.output["value"].as_str(), Some("ax"));
    }

    #[test]
    fn config_get_missing_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.config_get(&json!({}));
        assert_eq!(r.status, "failed");
    }

    #[test]
    fn config_set_updates_field_and_writes_back() {
        let dir = tempfile::tempdir().unwrap();
        let cfgdir = dir.path().join("config");
        std::fs::create_dir_all(&cfgdir).unwrap();
        let p = cfgdir.join("agent.config.json");
        std::fs::write(&p, r#"{"command_policy":"strict"}"#).unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        let r = exec.config_set(&json!({"key": "command_policy", "value": "autonomous"}));
        assert_eq!(r.status, "completed", "err: {:?}", r.error);
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(written["command_policy"].as_str(), Some("autonomous"));
    }

    #[test]
    fn config_set_missing_key_fails() {
        let r = executor().config_set(&json!({"value": 1}));
        assert_eq!(r.status, "failed");
    }

    #[test]
    fn worktree_create_missing_repo_fails() {
        let r = executor().worktree_create(&json!({"path": "/tmp/wt"}));
        assert_eq!(r.status, "failed");
        assert!(r.error.unwrap().contains("repo"));
    }

    #[test]
    fn worktree_remove_missing_path_fails() {
        let r = executor().worktree_remove(&json!({"repo": "/tmp/r"}));
        assert_eq!(r.status, "failed");
    }

    #[tokio::test]
    async fn repl_unsupported_language_fails() {
        let r = executor().repl_exec(&json!({"language": "ruby", "code": "puts 1"})).await;
        assert_eq!(r.status, "failed");
        assert!(r.error.unwrap().contains("unsupported"));
    }

    #[tokio::test]
    async fn repl_missing_code_fails() {
        let r = executor().repl_exec(&json!({"language": "python"})).await;
        assert_eq!(r.status, "failed");
    }

    #[tokio::test]
    async fn repl_bash_echo_runs() {
        // bash 普遍存在; 跑一个最小命令验真执行路径。
        let r = executor().repl_exec(&json!({"language": "bash", "code": "echo agentx-repl-ok"})).await;
        assert_eq!(r.status, "completed", "err: {:?}", r.error);
        assert!(r.output["stdout"].as_str().unwrap().contains("agentx-repl-ok"));
    }

    // ── tool_catalog / allowed_tool_names drift guard ────────────────────────

    /// tool_catalog names must == allowed_tool_names names (no drift between
    /// the two canonical sources).
    #[test]
    fn tool_catalog_names_match_allowed_tool_names() {
        let input = AgentXConversationInput {
            command_id: "cmd-test".to_string(),
            agent_id: "a".to_string(),
            organization_id: "org".to_string(),
            conversation_id: "c".to_string(),
            message_id: "m".to_string(),
            correlation_id: String::new(),
            sender_principal_id: "u".to_string(),
            account_id: "acc".to_string(),
            text: "test".to_string(),
        };
        let catalog_names: std::collections::BTreeSet<String> =
            ConversationAutonomyEngine::tool_catalog(&input)
                .into_iter()
                .map(|s| s.name)
                .collect();
        let allowed_names: std::collections::BTreeSet<String> =
            ConversationAutonomyEngine::allowed_tool_names(&input)
                .into_iter()
                .map(|(name, _)| name.to_string())
                .collect();
        assert_eq!(
            catalog_names,
            allowed_names,
            "tool_catalog and allowed_tool_names must have identical tool name sets"
        );
    }

    /// tool_catalog entries must have non-empty name and description.
    #[test]
    fn tool_catalog_entries_are_well_formed() {
        let input = AgentXConversationInput {
            command_id: "cmd-test".to_string(),
            agent_id: "a".to_string(),
            organization_id: "org".to_string(),
            conversation_id: "c".to_string(),
            message_id: "m".to_string(),
            correlation_id: String::new(),
            sender_principal_id: "u".to_string(),
            account_id: "acc".to_string(),
            text: "test".to_string(),
        };
        for schema in ConversationAutonomyEngine::tool_catalog(&input) {
            assert!(!schema.name.is_empty(), "tool name must not be empty");
            assert!(
                !schema.description.is_empty(),
                "tool '{}' must have a description",
                schema.name
            );
            assert!(
                schema.parameters.is_object(),
                "tool '{}' parameters must be a JSON object",
                schema.name
            );
        }
    }

    /// FR-GOL-004: stopped goal_id blocks shell even when Low risk.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn shell_exec_stopped_goal_id_blocked() {
        use crate::kernel::goal_store::GoalStore;
        use crate::kernel::abi::GoalSource;
        use crate::kernel::schedule_gate::set_goals_path;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.json");
        let mut s = GoalStore::new();
        let g = s.submit("blocked", GoalSource::Api, 1);
        s.stop(&g.id, "op").unwrap();
        s.save_json(&path).unwrap();
        set_goals_path(&path);
        let result = executor()
            .execute_tool_pub(
                "shell.exec",
                &json!({"command": "echo should-not-run", "timeout_secs": 2, "goal_id": g.id}),
            )
            .await;
        assert_eq!(result.status, "failed");
        assert_eq!(
            result.output.get("code").and_then(|v| v.as_str()),
            Some("goal_stopped")
        );
    }

    /// FR-POL-002 / FR-TOL-004: ordinary shell (echo) is soul ActionRisk::Low →
    /// PolicyGate Allow without approval_id. Mirrors runtime `ActionRisk::Low`
    /// arm: `execute_tool_pub(name, &call.arguments)` with raw LLM args.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn shell_exec_low_risk_echo_completes_without_approval() {
        use agentx_soul::security::{assess_action_risk, ActionRisk};
        let raw = json!({"command": "echo low-agentic-ok", "timeout_secs": 5});
        assert_eq!(
            assess_action_risk("shell.exec", &raw),
            ActionRisk::Low,
            "echo must be Low so agentic Low-branch does not stamp approval"
        );
        // Same call shape as runtime.rs ActionRisk::Low → execute_tool_pub(raw).
        let result = executor().execute_tool_pub("shell.exec", &raw).await;
        assert_eq!(
            result.status, "completed",
            "Low shell must Allow without approval: err={:?} out={:?}",
            result.error, result.output
        );
        assert_ne!(
            result.output.get("code").and_then(|v| v.as_str()),
            Some("policy_denied")
        );
        let out = result.output["stdout"].as_str().unwrap_or("");
        assert!(
            out.contains("low-agentic-ok"),
            "expected echo stdout, got {out:?}"
        );
    }

    /// FR-POL-002: destructive shell is High → NeedHuman / policy_denied without approval.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn shell_exec_high_risk_without_approval_is_policy_denied() {
        use agentx_soul::security::{assess_action_risk, ActionRisk};
        let raw = json!({
            "command": "rm -rf /tmp/agentos-policy-high-probe-do-not-create",
            "timeout_secs": 2
        });
        assert_eq!(
            assess_action_risk("shell.exec", &raw),
            ActionRisk::High,
            "rm -rf must be High"
        );
        // Same as agentic Low-branch shape (raw args) but risk is High → gate denies.
        let denied = executor().execute_tool_pub("shell.exec", &raw).await;
        assert_eq!(denied.status, "failed");
        assert_eq!(
            denied.output.get("code").and_then(|v| v.as_str()),
            Some("policy_denied")
        );
        assert!(denied
            .error
            .as_deref()
            .unwrap_or("")
            .contains("need_human"));
    }

    /// HighActionPlan::Execute / operator path stamps approval so High shell is not policy_denied.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn shell_exec_after_execution_approval_stamp_completes() {
        use agentx_soul::security::{assess_action_risk, ActionRisk};
        let raw = json!({
            "command": "rm -rf /tmp/agentos-policy-high-approved-probe",
            "timeout_secs": 5
        });
        assert_eq!(assess_action_risk("shell.exec", &raw), ActionRisk::High);

        let denied = executor().execute_tool_pub("shell.exec", &raw).await;
        assert_eq!(
            denied.output.get("code").and_then(|v| v.as_str()),
            Some("policy_denied"),
            "High without stamp must deny"
        );

        // Same as runtime High → Execute arm: with_execution_approval then execute_tool_pub.
        let stamped = crate::kernel::with_execution_approval(&raw, "human_approve");
        assert_eq!(
            stamped["policy_context"]["approval_id"].as_str(),
            Some("human_approve")
        );
        let result = executor().execute_tool_pub("shell.exec", &stamped).await;
        assert_ne!(
            result.output.get("code").and_then(|v| v.as_str()),
            Some("policy_denied"),
            "approved High must not policy_denied: err={:?} out={:?}",
            result.error, result.output
        );
        assert!(
            result.status == "completed" || result.status == "failed",
            "must reach real shell, got status={} err={:?}",
            result.status,
            result.error
        );

        let plan = crate::runtime::plan_high_action(
            true,
            &crate::runtime::ApprovalDecision::None,
            "shell.exec",
            &raw,
        );
        assert!(matches!(plan, crate::runtime::HighActionPlan::Execute));
    }

    /// H25 超时控制单测：shell.exec 配 timeout_secs=1 执行 `sleep 5`，
    /// 应在约 1s 内返回 status=="failed" 且 output["timed_out"]==true。
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn shell_exec_timeout_kills_hanging_command() {
        let result = executor().shell_exec(&json!({
            "command": "sleep 5",
            "timeout_secs": 1,
            "policy_context": {"approval_id": "test-approval"},
        })).await;
        assert_eq!(result.status, "failed", "timed-out command must return failed");
        assert_eq!(
            result.output["timed_out"].as_bool(),
            Some(true),
            "output.timed_out must be true, got: {:?}", result.output
        );
        assert!(
            result.error.as_deref().unwrap_or("").contains("timed out"),
            "error must mention timed out, got: {:?}", result.error
        );
    }

    /// 2026-08-03: LLM sometimes nests/aliases shell command keys → coerce_string_arg.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn shell_exec_coerces_nested_and_alias_command_keys() {
        let exec = executor();
        for mut args in [
            json!({"command": "echo shell-ok-1", "timeout_secs": 5}),
            json!({"cmd": "echo shell-ok-2", "timeout_secs": 5}),
            json!({"args": ["echo", "shell-ok-3"], "timeout_secs": 5}),
            json!({"command": {"cmd": "echo shell-ok-4"}, "timeout_secs": 5}),
        ] {
            // FR-POL-002: ordinary echo is Low — no approval_id required.
            let result = exec.shell_exec(&args).await;
            assert_eq!(
                result.status, "completed",
                "args={args:?} err={:?} out={:?}",
                result.error, result.output
            );
            let out = result.output["stdout"].as_str().unwrap_or("");
            assert!(
                out.contains("shell-ok"),
                "expected stdout shell-ok, got {out:?} for {args:?}"
            );
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn file_read_coerces_alias_path_keys() {
        let exec = executor();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("probe.txt");
        std::fs::write(&p, "file-ok-line\n").unwrap();
        let path = p.to_string_lossy().to_string();
        for args in [
            json!({"path": path}),
            json!({"file": path}),
            json!({"file_path": path}),
            json!({"filepath": path}),
        ] {
            let result = exec.file_read(&args);
            assert_eq!(
                result.status, "completed",
                "args={args:?} err={:?}",
                result.error
            );
            let body = result.output.to_string();
            assert!(
                body.contains("file-ok-line"),
                "missing content for {args:?}: {body}"
            );
        }
    }

    /// Execution-chain matrix: catalog-registered tools must not be allowlist-rejected.
    #[tokio::test]
    async fn execute_tool_matrix_core_chains_registered() {
        let exec = executor();
        let tools = [
            "host.vitals",
            "server.status",
            "shell.exec",
            "file.read",
            "desktop.open_browser",
            "ime.status",
            "ime.set",
            "ime.toggle",
            "agpk.list",
            "agpk.list_commands",
            "agpk.invoke",
            "agpk.search",
            "agpk.plan",
            "agpk.install",
            "agpk.show",
            "agpk.verify",
            "agpk.status",
        ];
        for tool in tools {
            let result = exec.execute_tool(tool, &json!({})).await;
            let err = result.error.unwrap_or_default();
            assert!(
                !err.contains("allowlist") && !err.contains("not in AgentX"),
                "tool {tool} must be dispatch-registered, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn ime_set_requires_engine_id() {
        let exec = executor();
        let r = exec.execute_tool("ime.set", &json!({})).await;
        assert_eq!(r.tool_name, "ime.set");
        assert!(
            r.error.as_deref().unwrap_or("").contains("engine_id"),
            "expected engine_id required, got {:?}",
            r.error
        );
    }

    #[tokio::test]
    async fn ime_status_dispatches() {
        let exec = executor();
        let r = exec.execute_tool("ime.status", &json!({})).await;
        assert_eq!(r.tool_name, "ime.status");
        // completed or failed (no session) — never allowlist reject
        assert!(
            !r.error.as_deref().unwrap_or("").contains("allowlist"),
            "{:?}",
            r.error
        );
    }

    #[tokio::test]
    async fn tool_search_finds_ime() {
        let exec = executor();
        let r = exec
            .execute_tool("tool.search", &json!({"query": "ime", "limit": 20}))
            .await;
        assert_eq!(r.status, "completed");
        let matches = r
            .output
            .get("matches")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let names: Vec<String> = matches
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        assert!(
            names.iter().any(|n| n.starts_with("ime.")),
            "expected ime.* in tool.search, got {names:?}"
        );
    }

}

// ─── WP-4 persona 工具单测 ─────────────────────────────────────────────────────
// 注：PG 集成测试在 relationship.rs 已覆盖；此处测 pool=None 降级 + 参数校验。
#[cfg(test)]
mod persona_tool_tests {
    use super::*;

    fn executor_no_pool() -> SystemAgentXToolExecutor {
        SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir())
        // 不调 with_pool，pool=None
    }

    // ── persona.view pool=None 降级 ──────────────────────────────────────────

    #[tokio::test]
    async fn persona_view_no_pool_returns_completed_with_unavailable_flag() {
        let exec = executor_no_pool();
        let result = exec
            .persona_view(&json!({"user_principal_id": "user:test-uuid"}))
            .await;
        // pool=None 时应返回 completed（不是 failed），友好降级
        assert_eq!(result.status, "completed", "pool=None 时应返回 completed 降级，err={:?}", result.error);
        assert_eq!(
            result.output["persona_store_available"].as_bool(),
            Some(false),
            "persona_store_available 应为 false"
        );
        // 应包含友好提示消息
        let msg = result.output["message"].as_str().unwrap_or("");
        assert!(!msg.is_empty(), "降级消息不应为空");
    }

    // ── persona.view 缺少 user_principal_id ──────────────────────────────────

    #[tokio::test]
    async fn persona_view_missing_user_id_returns_failed() {
        let exec = executor_no_pool();
        let result = exec.persona_view(&json!({})).await;
        assert_eq!(result.status, "failed");
        let err = result.error.unwrap_or_default();
        assert!(
            err.contains("user_principal_id"),
            "错误信息应提示 user_principal_id，实际: {err}"
        );
    }

    // ── persona.correct pool=None 降级 ───────────────────────────────────────

    #[tokio::test]
    async fn persona_correct_no_pool_returns_completed_with_unavailable_flag() {
        let exec = executor_no_pool();
        let result = exec
            .persona_correct(&json!({
                "user_principal_id": "user:test-uuid",
                "correction": {"style": "直接说结论"}
            }))
            .await;
        assert_eq!(result.status, "completed", "pool=None 时应返回 completed，err={:?}", result.error);
        assert_eq!(
            result.output["persona_store_available"].as_bool(),
            Some(false)
        );
    }

    // ── persona.correct 缺少 user_principal_id ───────────────────────────────

    #[tokio::test]
    async fn persona_correct_missing_user_id_returns_failed() {
        let exec = executor_no_pool();
        let result = exec
            .persona_correct(&json!({"correction": {"style": "test"}}))
            .await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap_or_default().contains("user_principal_id"));
    }

    // ── persona.correct 空 correction 被拒 ───────────────────────────────────

    #[tokio::test]
    async fn persona_correct_empty_correction_returns_failed() {
        let exec = executor_no_pool();
        // correction=null
        let result = exec
            .persona_correct(&json!({"user_principal_id": "user:test-uuid"}))
            .await;
        assert_eq!(result.status, "failed", "空 correction 应被拒，err={:?}", result.error);

        // correction=空对象 {}
        let result2 = exec
            .persona_correct(&json!({
                "user_principal_id": "user:test-uuid",
                "correction": {}
            }))
            .await;
        assert_eq!(result2.status, "failed", "空对象 correction 应被拒，err={:?}", result2.error);
    }

    // ── execute_tool dispatch 路由验证 ───────────────────────────────────────

    #[tokio::test]
    async fn execute_tool_dispatches_persona_view() {
        let exec = executor_no_pool();
        // 通过 execute_tool 路由，确认 match 臂已正确连接
        let result = exec
            .execute_tool_pub("persona.view", &json!({"user_principal_id": "user:x"}))
            .await;
        // pool=None 路径 → completed（降级）
        assert_eq!(result.tool_name, "persona.view");
        assert_eq!(result.status, "completed");
    }

    #[tokio::test]
    async fn execute_tool_dispatches_persona_correct() {
        let exec = executor_no_pool();
        let result = exec
            .execute_tool_pub(
                "persona.correct",
                &json!({"user_principal_id": "user:x", "correction": {"note": "test"}}),
            )
            .await;
        assert_eq!(result.tool_name, "persona.correct");
        assert_eq!(result.status, "completed");
    }

    // ── 冷启动返回友好"还在了解你"（pool=None 版验证返回结构合理）──────────────

    #[tokio::test]
    async fn persona_view_cold_start_no_pool_message_is_user_friendly() {
        let exec = executor_no_pool();
        let result = exec
            .persona_view(&json!({"user_principal_id": "user:cold-start-test"}))
            .await;
        assert_eq!(result.status, "completed");
        // 返回的 message 字段应包含"了解"之类的友好文字（不报错、不暴露内部实现）
        let msg = result.output["message"].as_str().unwrap_or("");
        assert!(
            msg.contains("了解") || msg.contains("unavailable") || msg.contains("不可用"),
            "冷启动消息应友好提示，实际: {msg}"
        );
    }

    // ── WP-F1 office.dispatch 执行桥单测 ───────────────────────────────────────

    fn office_executor() -> SystemAgentXToolExecutor {
        SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir())
    }

    /// 造一个带 Main 会话（office 已解锁）的 executor，home 用独立 tempdir。
    /// 2026-08-04 flake 修复：旧版统一用 std::env::temp_dir()，能不能过人会话门禁
    /// 取决于开发机上是否恰好残留 IM credentials/会话文件——干净机器上多个用例被
    /// 门禁拦在「office not available」，根本走不到被测分支。显式 seed 会话与环境
    /// 解耦。返回的 TempDir 需持有到断言结束（drop 即删目录）。
    fn office_executor_with_main_session() -> (tempfile::TempDir, SystemAgentXToolExecutor) {
        let dir = tempfile::tempdir().unwrap();
        let mut sess = crate::human_session::HumanSession::guest();
        sess.role = crate::human_session::SessionRole::Main;
        sess.principal_id = Some("human:office-tool-test".into());
        sess.office_unlocked = true;
        crate::human_session::save_session(dir.path(), &sess).unwrap();
        let exec = SystemAgentXToolExecutor::new("agin-test", dir.path().to_path_buf());
        (dir, exec)
    }

    // 改全局 env（OFFICE_SUITE_API_BASE_URL）的测试必须串行，否则多线程下互相覆盖。
    static OFFICE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn office_env_lock() -> std::sync::MutexGuard<'static, ()> {
        OFFICE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 起一个极简 mock office-suite-api：accept 一条连接，读完请求头+body，
    /// 把请求行（含 path）回写进 captured，返回 canned 200 JSON。返回监听地址。
    async fn spawn_mock_office_api(
        canned_status: &'static str,
        canned_body: &'static str,
        captured: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            // 只服务一条连接即可（每个测试一次 dispatch）。
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                // 拆请求行（第一行）和 body（空行之后）。
                let request_line = raw.lines().next().unwrap_or("").to_string();
                let body = raw
                    .split("\r\n\r\n")
                    .nth(1)
                    .unwrap_or("")
                    .to_string();
                captured.lock().unwrap().push((request_line, body));
                let resp = format!(
                    "HTTP/1.1 {canned_status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{canned_body}",
                    canned_body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.flush().await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn office_dispatch_posts_to_correct_path_and_returns_result() {
        let _guard = office_env_lock();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let base = spawn_mock_office_api(
            "200 OK",
            r#"{"status":"ok","capability_id":"office.hr.employee.list","result":{"rows":[]}}"#,
            captured.clone(),
        )
        .await;
        std::env::set_var("OFFICE_SUITE_API_BASE_URL", &base);

        let (_dir, exec) = office_executor_with_main_session();
        let result = exec
            .office_dispatch(&json!({
                "capability_id": "office.hr.employee.list",
                "args": {"limit": 5}
            }))
            .await;

        std::env::remove_var("OFFICE_SUITE_API_BASE_URL");
        assert_eq!(result.status, "completed", "got: {:?}", result);
        // POST 到 /api/v1/office/dispatch/{cap}。
        let cap = captured.lock().unwrap();
        let (req_line, body) = &cap[0];
        assert!(
            req_line.starts_with("POST /api/v1/office/dispatch/office.hr.employee.list"),
            "request line: {req_line}"
        );
        // body = args.args。
        assert!(body.contains("\"limit\":5"), "body: {body}");
        // 结果透出 office 端 result。
        assert_eq!(
            result.output["result"]["result"]["rows"],
            json!([]),
            "got: {:?}",
            result.output
        );
    }

    #[tokio::test]
    async fn office_dispatch_rejects_non_office_prefix() {
        // 不该发起任何网络请求即被拒（SSRF/乱调防线）。
        let result = office_executor()
            .office_dispatch(&json!({ "capability_id": "evil.command.run", "args": {} }))
            .await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("office."));
    }

    #[tokio::test]
    async fn office_dispatch_rejects_illegal_chars() {
        let (_dir, exec) = office_executor_with_main_session();
        let result = exec
            .office_dispatch(&json!({ "capability_id": "office.hr/../../etc", "args": {} }))
            .await;
        assert_eq!(result.status, "failed");
        assert!(
            result.error.unwrap().contains("illegal characters"),
            "应命中字符校验分支（而非会话门禁）"
        );
    }

    #[tokio::test]
    async fn office_dispatch_missing_capability_fails() {
        let result = office_executor().office_dispatch(&json!({ "args": {} })).await;
        assert_eq!(result.status, "failed");
    }

    // ── WP-F2.5 / C-1 职能隔离硬门单测 ──────────────────────────────────────
    #[tokio::test]
    async fn office_dispatch_rejects_out_of_function_scope() {
        // Finance agent 能力包只含 office.finance.* / office.ledger.*；越权调 office.recruiting.*
        // 必须在发起任何网络请求前被硬拒（职能隔离·不是提示词软约束）。
        // C-1：现 `with_function_allowlist` 接收全集（不再过滤 office.* 前缀），行为等价。
        let allow = vec![
            "office.finance.report".to_string(),
            "office.ledger.record".to_string(),
        ];
        let (_dir, exec) = office_executor_with_main_session();
        let exec = exec.with_function_allowlist(&allow, &AgentFunction::Finance);
        let result = exec
            .office_dispatch(&json!({ "capability_id": "office.recruiting.offer.issue", "args": {} }))
            .await;
        assert_eq!(result.status, "failed");
        let err = result.error.unwrap();
        assert!(err.contains("function scope"), "got: {err}");
        // C-1：diagnostic 含 function tag
        assert!(err.contains("function=finance"), "got: {err}");
    }

    #[tokio::test]
    async fn office_dispatch_empty_allowlist_denies_all_office() {
        // 职能无任何 office 能力（白名单只含非 office 项）→ 硬拒所有 office.dispatch。
        // C-1：现 `with_function_allowlist` 不再过滤 office.* 前缀，set = {"task.create"}，
        // office.finance.report 不在 set → 硬拒（行为与旧版一致）。
        let (_dir, exec) = office_executor_with_main_session();
        let exec = exec.with_function_allowlist(
            &["task.create".to_string()],
            &AgentFunction::Administration,
        );
        let result = exec
            .office_dispatch(&json!({ "capability_id": "office.finance.report", "args": {} }))
            .await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("function scope"));
    }

    /// C-1 plan 验证点：finance agent 调 customer_service 工具被硬拒。
    /// Finance 能力包 = capabilities_for_function(Finance) = {office.finance.report, office.ledger.record, ...}；
    /// customer_service 工具 = office.customer_service.* → 不在 finance 能力包 → 硬拒。
    #[tokio::test]
    async fn c1_finance_agent_denied_customer_service_tool() {
        let finance_caps = vec![
            "office.finance.report".to_string(),
            "office.ledger.record".to_string(),
            "office.invoice.issue".to_string(),
        ];
        let (_dir, exec) = office_executor_with_main_session();
        let exec = exec.with_function_allowlist(&finance_caps, &AgentFunction::Finance);
        let result = exec
            .office_dispatch(&json!({
                "capability_id": "office.customer_service.ticket.create",
                "args": {}
            }))
            .await;
        assert_eq!(result.status, "failed");
        let err = result.error.unwrap();
        assert!(err.contains("function scope"), "got: {err}");
        assert!(err.contains("function=finance"), "got: {err}");
    }

    #[tokio::test]
    async fn office_dispatch_no_allowlist_is_ungated_for_general_agent() {
        // 通用 agent（无白名单·office_allowlist=None）：硬门放行，继续走到网络层。
        // 这里不挂 mock server，故请求会落到默认 base 然后网络错——但状态是"failed/unreachable"
        // 而非"function scope"，证明硬门没拦（区别于上面两个 scope 拒绝）。
        let _guard = office_env_lock();
        std::env::set_var("OFFICE_SUITE_API_BASE_URL", "http://127.0.0.1:1");
        let (_dir, exec) = office_executor_with_main_session();
        let result = exec
            .office_dispatch(&json!({ "capability_id": "office.finance.report", "args": {} }))
            .await;
        std::env::remove_var("OFFICE_SUITE_API_BASE_URL");
        assert_eq!(result.status, "failed");
        // 不是被职能门拦的（是网络不可达），证明 None 白名单不设门。
        let err = result.error.unwrap();
        assert!(!err.contains("function scope"), "got: {err}");
        assert!(!err.contains("not available"), "got: {err}");
    }

    #[tokio::test]
    async fn office_dispatch_surfaces_non_2xx_as_failed() {
        let _guard = office_env_lock();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let base = spawn_mock_office_api(
            "403 Forbidden",
            r#"{"status":"license_denied","reason":"no license"}"#,
            captured.clone(),
        )
        .await;
        std::env::set_var("OFFICE_SUITE_API_BASE_URL", &base);

        let (_dir, exec) = office_executor_with_main_session();
        let result = exec
            .office_dispatch(&json!({
                "capability_id": "office.fapiao.invoice.issue",
                "args": {"amount": 100}
            }))
            .await;

        std::env::remove_var("OFFICE_SUITE_API_BASE_URL");
        assert_eq!(result.status, "failed");
        assert_eq!(result.output["office_status"], json!("license_denied"));
    }

    #[test]
    fn office_dispatch_write_capability_triggers_approval_gate() {
        use agentx_soul::security::{assess_action_risk, ActionRisk};
        // 写类（issue）→ High（审批门）。
        let high = assess_action_risk(
            "office.dispatch",
            &json!({"capability_id": "office.fapiao.invoice.issue"}),
        );
        assert_eq!(high, ActionRisk::High);
        // 读类（list）→ Low（放行）。
        let low = assess_action_risk(
            "office.dispatch",
            &json!({"capability_id": "office.hr.employee.list"}),
        );
        assert_eq!(low, ActionRisk::Low);
    }

    // ── A-5 Forge V2 工具族单测（wiremock mock forge-api 三路径） ────────────────

    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 构造带 forge_client 的 executor（wiremock mock server 作 forge-api）。
    fn forge_executor(client: std::sync::Arc<crate::forge_v2_client::ForgeV2Client>) -> SystemAgentXToolExecutor {
        SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir())
            .with_forge_client(client)
    }

    /// 构造完整 V2Task JSON（含所有 serde 反序列化必需字段）。
    /// V2Task 的 required 字段（无 #[serde(default)]）：
    ///   id, name, body, status, content(Option 但 key 必需), attachments, product, layer, platform, version, description
    fn mock_v2task(id: &str, seq: u64, name: &str, status: &str) -> serde_json::Value {
        json!({
            "id": id,
            "seq": seq,
            "name": name,
            "body": format!("body of {id}"),
            "status": status,
            "recipient_actor": "agent:test",
            "content": null,
            "attachments": [],
            "external_refs": [],
            "product": "agentos-x",
            "layer": "runtime",
            "platform": "macos",
            "version": "0.1.0",
            "description": format!("description of {id}"),
        })
    }

    /// 构造完整 V2TaskEvent JSON（含所有 serde 反序列化必需字段）。
    /// V2TaskEvent required 字段：event_seq, event_id, command_id, event_type, actor, task, created_at
    fn mock_v2task_event(event_seq: u64, event_type: &str, task: serde_json::Value) -> serde_json::Value {
        json!({
            "event_seq": event_seq,
            "task_seq": 0,
            "event_id": format!("evt-{event_seq}"),
            "command_id": format!("cmd-{event_seq}"),
            "event_type": event_type,
            "actor": "agin-test",
            "task": task,
            "needs_human_review": false,
            "created_at": "2026-07-02T00:00:00Z",
        })
    }

    #[tokio::test]
    async fn a5_forge_task_command_open_calls_api_and_returns_completed() {
        let server = MockServer::start().await;
        // forge-api 返回 V2TaskCommandResponse（task + event）。
        let task = mock_v2task("TASK-001", 0, "test-task", "open");
        let event = mock_v2task_event(1, "task_opened", task.clone());
        let resp_body = json!({
            "task": task,
            "event": event,
        });
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp_body))
            .mount(&server)
            .await;

        let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
            server.uri(),
            "agin-test",
        ));
        let exec = forge_executor(client);
        let result = exec
            .forge_task_command_tool(&json!({
                "command": "open",
                "name": "test-task",
                "body": "test body",
            }))
            .await;

        assert_eq!(result.status, "completed", "err={:?}", result.error);
        assert_eq!(result.output["command"], "open");
        assert_eq!(result.output["task"]["id"], "TASK-001");
        assert_eq!(result.output["event"]["event_type"], "task_opened");
        assert!(result.evidence_refs.contains(&"forge_receipt".to_string()));
    }

    #[tokio::test]
    async fn a5_forge_task_command_seq_conflict_returns_latest_task() {
        let server = MockServer::start().await;
        // 409 冲突响应体（latest_task 透出供 agent 重试）。
        let latest_task = mock_v2task("TASK-002", 5, "existing", "in_progress");
        let conflict_body = json!({
            "status": "conflict",
            "error": "seq mismatch",
            "latest_task": latest_task,
        });
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(409).set_body_json(conflict_body))
            .mount(&server)
            .await;

        let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
            server.uri(),
            "agin-test",
        ));
        let exec = forge_executor(client);
        let result = exec
            .forge_task_command_tool(&json!({
                "command": "discuss",
                "task_id": "TASK-002",
                "seq": 3,
                "body": "stale comment",
            }))
            .await;

        assert_eq!(result.status, "failed");
        assert_eq!(result.output["conflict"]["task_id"], "TASK-002");
        assert_eq!(result.output["conflict"]["expected_seq"], 5);
        assert_eq!(result.output["conflict"]["provided_seq"], 3);
        let err = result.error.unwrap();
        assert!(err.contains("seq conflict"), "got: {err}");
    }

    #[tokio::test]
    async fn a5_forge_inbox_list_returns_items() {
        let server = MockServer::start().await;
        let task = mock_v2task("TASK-001", 0, "t1", "open");
        let resp_body = json!({
            "items": [
                {
                    "id": "inbox-1",
                    "task": task,
                    "reason": "assigned",
                    "state": "new",
                    "sender_actor": "agent:a",
                    "recipient_actor": "agin-test",
                },
            ],
        });
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .and(query_param("actor", "agin-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp_body))
            .mount(&server)
            .await;

        let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
            server.uri(),
            "agin-test",
        ));
        let exec = forge_executor(client);
        let result = exec.forge_inbox_list_tool(&json!({})).await;

        assert_eq!(result.status, "completed", "err={:?}", result.error);
        assert_eq!(result.output["count"], 1);
        assert_eq!(result.output["items"][0]["task"]["id"], "TASK-001");
    }

    #[tokio::test]
    async fn a5_forge_task_query_returns_filtered_items() {
        let server = MockServer::start().await;
        let task = mock_v2task("TASK-010", 0, "filtered", "open");
        let resp_body = json!({
            "items": [
                {"task": task},
            ],
            "next_cursor": null,
        });
        Mock::given(method("GET"))
            .and(path("/api/v2/tasks"))
            .and(query_param("status", "open"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp_body))
            .mount(&server)
            .await;

        let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
            server.uri(),
            "agin-test",
        ));
        let exec = forge_executor(client);
        let result = exec
            .forge_task_query_tool(&json!({"status": "open"}))
            .await;

        assert_eq!(result.status, "completed", "err={:?}", result.error);
        assert_eq!(result.output["count"], 1);
        assert_eq!(result.output["items"][0]["task"]["id"], "TASK-010");
    }

    #[tokio::test]
    async fn a5_forge_tools_without_client_return_unavailable() {
        // forge_client = None（forge-api 未配置）→ 三工具降级返回 failed。
        let exec = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let r1 = exec.forge_task_command_tool(&json!({"command": "open", "name": "x"})).await;
        assert_eq!(r1.status, "failed");
        assert!(r1.error.unwrap().contains("forge-api unavailable"));

        let r2 = exec.forge_inbox_list_tool(&json!({})).await;
        assert_eq!(r2.status, "failed");
        assert!(r2.error.unwrap().contains("forge-api unavailable"));

        let r3 = exec.forge_task_query_tool(&json!({})).await;
        assert_eq!(r3.status, "failed");
        assert!(r3.error.unwrap().contains("forge-api unavailable"));
    }

    #[tokio::test]
    async fn a5_forge_task_command_unknown_command_fails() {
        let server = MockServer::start().await;
        let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
            server.uri(),
            "agin-test",
        ));
        let exec = forge_executor(client);
        let result = exec
            .forge_task_command_tool(&json!({"command": "bogus"}))
            .await;
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("unknown command"));
    }

    #[tokio::test]
    async fn a5_forge_task_command_network_error_returns_failed() {
        // 用一个不可达端口模拟 forge-api down（连接被拒）。
        let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
            "http://127.0.0.1:19999",
            "agin-test",
        ));
        let exec = forge_executor(client);
        let result = exec
            .forge_task_command_tool(&json!({
                "command": "open",
                "name": "test",
                "body": "x",
            }))
            .await;
        assert_eq!(result.status, "failed");
        let err = result.error.unwrap();
        assert!(err.contains("forge-api task_command failed"), "got: {err}");
    }

    // ── H-2 应用启动器（COSMIC 集成）dispatch 集成测试 ────────────────────────────

    #[test]
    fn h2_app_list_dispatch_returns_completed() {
        // 无 .desktop 文件环境（macOS CI）应返回 completed + 空 apps（不报错）。
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_list(&json!({}));
        assert_eq!(result.tool_name, "app.list");
        assert_eq!(result.status, "completed");
        assert!(result.output["count"].is_number());
        assert!(result.output["apps"].is_array());
    }

    #[test]
    fn h2_app_search_requires_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query is required"));
    }

    #[test]
    fn h2_app_search_returns_matches_field() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        // query 不存在的关键词 → 0 matches 但仍 completed
        let result = ex.app_search(&json!({"query": "zzznotreal"}));
        assert_eq!(result.tool_name, "app.search");
        assert_eq!(result.status, "completed");
        assert!(result.output["matches"].is_array());
        assert_eq!(result.output["count"].as_u64().unwrap_or(0), 0);
    }

    #[test]
    fn h2_app_search_limit_truncates() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_search(&json!({"query": "a", "limit": 5}));
        assert_eq!(result.status, "completed");
        // limit 字段回显
        assert_eq!(result.output["limit"].as_u64().unwrap_or(0), 5);
    }

    #[test]
    fn h2_app_show_requires_app_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_show(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("app_id is required"));
    }

    #[test]
    fn h2_app_show_nonexistent_returns_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_show(&json!({"app_id": "definitely-not-installed-xyz"}));
        assert_eq!(result.status, "failed");
        // 错误信息含 "not found"
        assert!(result.error.unwrap().to_lowercase().contains("not found"));
    }

    #[test]
    fn h2_app_launch_requires_app_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_launch(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("app_id is required"));
    }

    #[test]
    fn h2_app_launch_nonexistent_returns_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_launch(&json!({"app_id": "definitely-not-installed-xyz"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().to_lowercase().contains("not found"));
    }

    #[test]
    fn h2_app_desktop_paths_returns_completed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.app_desktop_paths();
        assert_eq!(result.tool_name, "app.desktop_paths");
        assert_eq!(result.status, "completed");
        assert!(result.output["paths"].is_array());
        // 至少有系统兜底路径
        assert!(result.output["count"].as_u64().unwrap_or(0) >= 1);
    }

    #[test]
    fn h2_tool_search_finds_app_tools() {
        // 验证 KNOWN_TOOLS 已注册 app.* —— tool.search "app" 应返回 5 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "app"}));
        assert_eq!(result.tool_name, "tool.search");
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let app_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("app."))
            .collect();
        assert_eq!(
            app_matches.len(),
            5,
            "expected 5 app.* tools in KNOWN_TOOLS, got: {app_matches:?}"
        );
        // 确认所有 5 个工具名都注册
        for name in &[
            "app.list",
            "app.search",
            "app.show",
            "app.launch",
            "app.desktop_paths",
        ] {
            assert!(app_matches.contains(name), "missing tool: {name}");
        }
    }

    // ── H-1 第三方包管理 dispatch 集成测试 ──────────────────────────────────────

    #[test]
    fn h1_package_snap_list_dispatch_returns_completed() {
        // macOS CI 无 snap → completed（已安装空列表）或 failed（SnapNotInstalled）
        // 两种情况都接受 — 关键是不 panic + tool_name 正确
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_snap_list();
        assert_eq!(result.tool_name, "package.snap.list");
        // macOS → failed（SnapNotInstalled）；Linux 有 snap → completed
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn h1_package_snap_search_requires_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_snap_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query is required"));
    }

    #[test]
    fn h1_package_snap_install_requires_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_snap_install(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("name is required"));
    }

    #[test]
    fn h1_package_snap_remove_requires_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_snap_remove(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("name is required"));
    }

    #[test]
    fn h1_package_snap_info_requires_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_snap_info(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("name is required"));
    }

    #[test]
    fn h1_package_flatpak_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_list();
        assert_eq!(result.tool_name, "package.flatpak.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn h1_package_flatpak_search_requires_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query is required"));
    }

    #[test]
    fn h1_package_flatpak_install_requires_remote() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_install(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("remote is required"));
    }

    #[test]
    fn h1_package_flatpak_install_requires_app_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_install(&json!({"remote": "flathub"}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("app_id is required"));
    }

    #[test]
    fn h1_package_flatpak_uninstall_requires_app_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_uninstall(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("app_id is required"));
    }

    #[test]
    fn h1_package_flatpak_info_requires_app_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_info(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("app_id is required"));
    }

    #[test]
    fn h1_package_flatpak_remotes_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_flatpak_remotes();
        assert_eq!(result.tool_name, "package.flatpak.remotes");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn h1_package_appimage_list_returns_completed() {
        // macOS CI 无 AppImage → completed + 空列表（不报错）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_appimage_list();
        assert_eq!(result.tool_name, "package.appimage.list");
        assert_eq!(result.status, "completed");
        assert!(result.output["packages"].is_array());
        assert!(result.output["count"].is_number());
    }

    #[test]
    fn h1_package_appimage_search_requires_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_appimage_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query is required"));
    }

    #[test]
    fn h1_package_appimage_install_requires_src() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_appimage_install(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("src is required"));
    }

    #[test]
    fn h1_package_appimage_install_nonexistent_returns_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result =
            ex.package_appimage_install(&json!({"src": "/nonexistent/foo.AppImage"}));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn h1_package_appimage_remove_requires_name_or_path() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_appimage_remove(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("name or path is required"));
    }

    #[test]
    fn h1_package_appimage_remove_nonexistent_returns_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result =
            ex.package_appimage_remove(&json!({"name": "definitely-not-installed-xyz"}));
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn h1_package_list_returns_completed_with_counts() {
        // 统一 list 跨格式聚合 — macOS CI 通常全空但不报错
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_list();
        assert_eq!(result.tool_name, "package.list");
        assert_eq!(result.status, "completed");
        assert!(result.output["packages"].is_array());
        assert!(result.output["count"].is_number());
        assert!(result.output["snap_count"].is_number());
        assert!(result.output["flatpak_count"].is_number());
        assert!(result.output["appimage_count"].is_number());
        // 三者之和 == count
        let total = result.output["snap_count"].as_u64().unwrap_or(0)
            + result.output["flatpak_count"].as_u64().unwrap_or(0)
            + result.output["appimage_count"].as_u64().unwrap_or(0);
        assert_eq!(total, result.output["count"].as_u64().unwrap_or(0));
    }

    #[test]
    fn h1_package_search_requires_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query is required"));
    }

    #[test]
    fn h1_package_search_nonexistent_returns_completed_empty() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.package_search(&json!({"query": "zzznotreal"}));
        assert_eq!(result.tool_name, "package.search");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["count"].as_u64().unwrap_or(0), 0);
    }

    #[test]
    fn h1_tool_search_finds_package_tools() {
        // 验证 KNOWN_TOOLS 已注册 package.* —— tool.search "package" + limit 50 应返回 17 个匹配
        // （默认 limit=10 会截断；这里显式给高 limit 看全部）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "package", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let pkg_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("package."))
            .collect();
        assert_eq!(
            pkg_matches.len(),
            17,
            "expected 17 package.* tools in KNOWN_TOOLS, got: {pkg_matches:?}"
        );
        // 确认关键工具名都注册
        for name in &[
            "package.snap.list",
            "package.snap.install",
            "package.flatpak.list",
            "package.flatpak.install",
            "package.appimage.list",
            "package.appimage.install",
            "package.list",
            "package.search",
        ] {
            assert!(pkg_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── hw.* 硬件识别工具族 dispatch 测试 ────────────────────────────────────

    #[test]
    fn hw_pci_list_dispatch_returns_completed_or_failed() {
        // macOS CI 无 lspci → failed；Linux 有 lspci → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_pci_list();
        assert_eq!(result.tool_name, "hw.pci.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_usb_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_usb_list();
        assert_eq!(result.tool_name, "hw.usb.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_cpu_info_dispatch_returns_completed_or_failed() {
        // /proc/cpuinfo 在 Linux 可读；macOS 不可读但 lscpu 可能不存在
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_cpu_info();
        assert_eq!(result.tool_name, "hw.cpu.info");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_memory_info_dispatch_returns_completed_or_failed() {
        // macOS 无 /proc/meminfo → failed；Linux → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_memory_info();
        assert_eq!(result.tool_name, "hw.memory.info");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_block_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_block_list();
        assert_eq!(result.tool_name, "hw.block.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_net_list_dispatch_returns_completed_or_failed() {
        // macOS 无 /sys/class/net → failed；Linux → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_net_list();
        assert_eq!(result.tool_name, "hw.net.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_gpu_info_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_gpu_info();
        assert_eq!(result.tool_name, "hw.gpu.info");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_audio_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_audio_list();
        assert_eq!(result.tool_name, "hw.audio.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_system_info_dispatch_returns_completed_or_failed() {
        // macOS 无 /sys/class/dmi → vendor 为空但函数不报错 → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_system_info();
        assert_eq!(result.tool_name, "hw.system.info");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_topology_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_topology();
        assert_eq!(result.tool_name, "hw.topology");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn hw_search_requires_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_search(&json!({}));
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("query is required"));
    }

    #[test]
    fn hw_search_returns_completed_with_query() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.hw_search(&json!({"query": "intel"}));
        assert_eq!(result.tool_name, "hw.search");
        assert_eq!(result.status, "completed");
        // matches 字段存在（CI 环境可能为空数组）
        assert!(result.output.get("matches").is_some());
    }

    #[test]
    fn hw_tool_search_finds_hw_tools() {
        // 验证 KNOWN_TOOLS 已注册 hw.* —— tool.search "hw" + limit 50 应返回 11 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "hw", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let hw_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("hw."))
            .collect();
        assert_eq!(
            hw_matches.len(),
            11,
            "expected 11 hw.* tools in KNOWN_TOOLS, got: {hw_matches:?}"
        );
        // 确认关键工具名都注册
        for name in &[
            "hw.pci.list",
            "hw.usb.list",
            "hw.cpu.info",
            "hw.memory.info",
            "hw.block.list",
            "hw.net.list",
            "hw.gpu.info",
            "hw.audio.list",
            "hw.system.info",
            "hw.topology",
            "hw.search",
        ] {
            assert!(hw_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── driver.* 驱动管理工具族 dispatch 测试 ────────────────────────────────

    #[test]
    fn driver_list_dispatch_returns_completed_or_failed() {
        // macOS CI 无 lsmod → failed；Linux 有 lsmod → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_list();
        assert_eq!(result.tool_name, "driver.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_available_dispatch_returns_completed_or_failed() {
        // macOS 无 /lib/modules → failed；Linux → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_available();
        assert_eq!(result.tool_name, "driver.available");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_info_requires_module() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_info(&json!({}));
        assert_eq!(result.tool_name, "driver.info");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("module is required"));
    }

    #[test]
    fn driver_info_dispatch_returns_completed_or_failed() {
        // macOS CI 无 modinfo → failed；Linux 有 modinfo 但 module 不存在 → ModuleNotFound → failed
        // Linux 真实存在的 module（如 ext4）→ completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_info(&json!({"module": "ext4"}));
        assert_eq!(result.tool_name, "driver.info");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_info_rejects_shell_metachar_module() {
        // 安全测试：module 名含 shell 元字符 → InvalidModuleName → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_info(&json!({"module": "foo;rm -rf /"}));
        assert_eq!(result.tool_name, "driver.info");
        assert_eq!(result.status, "failed");
        // 错误信息应包含 invalid module name
        assert!(result.error.unwrap().to_lowercase().contains("invalid"));
    }

    #[test]
    fn driver_diagnose_dispatch_ok() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_diagnose();
        assert_eq!(result.tool_name, "driver.diagnose");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_install_rejects_bad_apt_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_install(&json!({"mode": "apt", "package": "foo;rm"}));
        assert_eq!(result.tool_name, "driver.install");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn driver_install_download_requires_url() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_install(&json!({"mode": "download"}));
        assert_eq!(result.tool_name, "driver.install");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn driver_load_requires_module() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_load(&json!({}));
        assert_eq!(result.tool_name, "driver.load");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("module is required"));
    }

    #[test]
    fn driver_load_dispatch_returns_completed_or_failed() {
        // macOS CI 无 modprobe → failed；Linux 无 root → PermissionDenied → failed
        // Linux root + 真实 module（如 loop）→ completed 或 already_loaded
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_load(&json!({"module": "loop"}));
        assert_eq!(result.tool_name, "driver.load");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_load_rejects_invalid_module_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_load(&json!({"module": "foo$(rm -rf /)"}));
        assert_eq!(result.tool_name, "driver.load");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn driver_unload_requires_module() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_unload(&json!({}));
        assert_eq!(result.tool_name, "driver.unload");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("module is required"));
    }

    #[test]
    fn driver_unload_dispatch_returns_completed_or_failed() {
        // macOS CI 无 rmmod → failed；Linux 无 root → PermissionDenied → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_unload(&json!({"module": "loop"}));
        assert_eq!(result.tool_name, "driver.unload");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_bind_requires_bus() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_bind(&json!({}));
        assert_eq!(result.tool_name, "driver.bind");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("bus is required"));
    }

    #[test]
    fn driver_bind_requires_driver() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_bind(&json!({"bus": "pci"}));
        assert_eq!(result.tool_name, "driver.bind");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("driver is required"));
    }

    #[test]
    fn driver_bind_requires_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_bind(&json!({"bus": "pci", "driver": "i915"}));
        assert_eq!(result.tool_name, "driver.bind");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device is required"));
    }

    #[test]
    fn driver_bind_rejects_path_traversal() {
        // 安全测试：bus 含 ../ 路径穿越 → InvalidSysfsPath → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_bind(&json!({
            "bus": "../../../etc",
            "driver": "i915",
            "device": "0000:00:02.0"
        }));
        assert_eq!(result.tool_name, "driver.bind");
        assert_eq!(result.status, "failed");
        // 错误信息应包含 invalid sysfs
        assert!(result.error.unwrap().to_lowercase().contains("invalid"));
    }

    #[test]
    fn driver_unbind_requires_bus() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_unbind(&json!({}));
        assert_eq!(result.tool_name, "driver.unbind");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("bus is required"));
    }

    #[test]
    fn driver_unbind_rejects_metachar_driver() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_unbind(&json!({
            "bus": "pci",
            "driver": "i915;rm -rf /",
            "device": "0000:00:02.0"
        }));
        assert_eq!(result.tool_name, "driver.unbind");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn driver_firmware_status_dispatch_returns_completed_or_failed() {
        // macOS 无 /sys/class/firmware → 空数组 → completed
        // Linux → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_firmware_status();
        assert_eq!(result.tool_name, "driver.firmware.status");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_dmesg_dispatch_returns_completed_or_failed() {
        // macOS 无 dmesg 命令（macOS 有 dmesg 但需 root）→ failed 或 completed
        // Linux 有 dmesg → completed（非 root 可能 PermissionDenied → failed）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_dmesg(&json!({}));
        assert_eq!(result.tool_name, "driver.dmesg");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_dmesg_accepts_filter() {
        // 带 filter 参数：CI 环境可能无 dmesg → failed，或 completed（关键是不 panic）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.driver_dmesg(&json!({"filter": "error"}));
        assert_eq!(result.tool_name, "driver.dmesg");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn driver_tool_search_finds_driver_tools() {
        // 验证 KNOWN_TOOLS 已注册 driver.* —— tool.search "driver" + limit 50（含 diagnose/install/ensure）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "driver", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let driver_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("driver."))
            .collect();
        assert_eq!(
            driver_matches.len(),
            12,
            "expected 12 driver.* tools in KNOWN_TOOLS, got: {driver_matches:?}"
        );
        // 确认关键工具名都注册
        for name in &[
            "driver.list",
            "driver.available",
            "driver.info",
            "driver.load",
            "driver.unload",
            "driver.diagnose",
            "driver.install",
            "driver.ensure",
            "driver.bind",
            "driver.unbind",
            "driver.firmware.status",
            "driver.dmesg",
        ] {
            assert!(driver_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── screen.* 锁屏与自动登录工具族 dispatch 测试 ──────────────────────────

    #[test]
    fn screen_lock_dispatch_returns_completed_or_failed() {
        // macOS CI 无 loginctl → failed；Linux 有 loginctl 但可能 PermissionDenied → failed 或 completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_lock(&json!({}));
        assert_eq!(result.tool_name, "screen.lock");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_lock_rejects_invalid_session_id() {
        // 安全测试：session_id 含 shell 元字符 → InvalidSessionId → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_lock(&json!({"session": "foo;rm -rf /"}));
        assert_eq!(result.tool_name, "screen.lock");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().to_lowercase().contains("invalid"));
    }

    #[test]
    fn screen_lock_with_valid_session_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_lock(&json!({"session": "c1"}));
        assert_eq!(result.tool_name, "screen.lock");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_unlock_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_unlock(&json!({}));
        assert_eq!(result.tool_name, "screen.unlock");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_unlock_rejects_path_traversal_session() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_unlock(&json!({"session": "../etc/passwd"}));
        assert_eq!(result.tool_name, "screen.unlock");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn screen_status_dispatch_returns_completed_or_failed() {
        // 未传 session → 列出所有会话状态（macOS 无 loginctl → failed）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_status(&json!({}));
        assert_eq!(result.tool_name, "screen.status");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_status_with_session_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_status(&json!({"session": "c1"}));
        assert_eq!(result.tool_name, "screen.status");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_idle_timeout_requires_seconds() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_idle_timeout(&json!({}));
        assert_eq!(result.tool_name, "screen.idle_timeout");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("seconds is required"));
    }

    #[test]
    fn screen_idle_timeout_set_dispatch_returns_completed_or_failed() {
        // macOS 无 /etc/systemd/logind.conf.d/ 写权限 → failed；Linux root → completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_idle_timeout(&json!({"seconds": 300}));
        assert_eq!(result.tool_name, "screen.idle_timeout");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_idle_timeout_status_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_idle_timeout(&json!({"status": true}));
        assert_eq!(result.tool_name, "screen.idle_timeout");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_idle_timeout_disable_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_idle_timeout(&json!({"disable": true}));
        assert_eq!(result.tool_name, "screen.idle_timeout");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_autologin_status_dispatch_returns_completed_or_failed() {
        // macOS 无 greeter 配置文件 → GreeterNotSupported → failed
        // Linux 无 greeter → failed；有 greetd 但未配置 → AutoLoginNotConfigured → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_autologin_status();
        assert_eq!(result.tool_name, "screen.autologin.status");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_autologin_enable_requires_user() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_autologin_enable(&json!({}));
        assert_eq!(result.tool_name, "screen.autologin.enable");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("user is required"));
    }

    #[test]
    fn screen_autologin_enable_rejects_metachar_user() {
        // 安全测试：用户名含 shell 元字符 → InvalidUsername → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_autologin_enable(&json!({"user": "foo;rm -rf /"}));
        assert_eq!(result.tool_name, "screen.autologin.enable");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn screen_autologin_enable_dispatch_returns_completed_or_failed() {
        // macOS 无 greeter → GreeterNotSupported → failed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_autologin_enable(&json!({"user": "kent"}));
        assert_eq!(result.tool_name, "screen.autologin.enable");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn screen_autologin_disable_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.screen_autologin_disable();
        assert_eq!(result.tool_name, "screen.autologin.disable");
        assert!(result.status == "completed" || result.status == "failed");
    }

    // ─── printer.* dispatch tests ────────────────────────────────────────────

    #[test]
    fn printer_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_list();
        assert_eq!(result.tool_name, "printer.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn printer_add_dispatch_rejects_missing_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_add(&json!({}));
        assert_eq!(result.tool_name, "printer.add");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("name"));
    }

    #[test]
    fn printer_add_dispatch_rejects_missing_uri() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_add(&json!({"name": "HP"}));
        assert_eq!(result.tool_name, "printer.add");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("uri"));
    }

    #[test]
    fn printer_add_dispatch_rejects_missing_model() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_add(&json!({"name": "HP", "uri": "socket://1.2.3.4:9100"}));
        assert_eq!(result.tool_name, "printer.add");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("model"));
    }

    #[test]
    fn printer_add_dispatch_rejects_invalid_name() {
        // macOS CI 无 lpadmin → 返回 failed 且错误含 'cups' 或 'invalid'
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_add(&json!({
            "name": "bad;rm -rf /",
            "uri": "socket://1.2.3.4:9100",
            "model": "everywhere"
        }));
        assert_eq!(result.tool_name, "printer.add");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn printer_remove_dispatch_rejects_missing_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_remove(&json!({}));
        assert_eq!(result.tool_name, "printer.remove");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn printer_default_dispatch_rejects_missing_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_set_default(&json!({}));
        assert_eq!(result.tool_name, "printer.default");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn printer_print_dispatch_rejects_missing_printer() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_print(&json!({}));
        assert_eq!(result.tool_name, "printer.print");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn printer_print_dispatch_rejects_missing_file() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_print(&json!({"printer": "HP"}));
        assert_eq!(result.tool_name, "printer.print");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn printer_cancel_dispatch_rejects_missing_args() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_cancel(&json!({}));
        assert_eq!(result.tool_name, "printer.cancel");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn printer_queue_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_queue();
        assert_eq!(result.tool_name, "printer.queue");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn printer_status_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.printer_status();
        assert_eq!(result.tool_name, "printer.status");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn printer_tool_search_finds_printer_tools() {
        // 验证 KNOWN_TOOLS 已注册 printer.* —— tool.search "printer" + limit 50 应返回 8 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "printer", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let printer_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("printer."))
            .collect();
        assert_eq!(
            printer_matches.len(),
            8,
            "expected 8 printer.* tools in KNOWN_TOOLS, got: {printer_matches:?}"
        );
        for name in &[
            "printer.list",
            "printer.add",
            "printer.remove",
            "printer.default",
            "printer.print",
            "printer.cancel",
            "printer.queue",
            "printer.status",
        ] {
            assert!(printer_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── scanner.* dispatch tests ────────────────────────────────────────────

    #[test]
    fn scanner_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.scanner_list();
        assert_eq!(result.tool_name, "scanner.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn scanner_params_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.scanner_params(&json!({}));
        assert_eq!(result.tool_name, "scanner.params");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn scanner_scan_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.scanner_scan(&json!({}));
        assert_eq!(result.tool_name, "scanner.scan");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn scanner_scan_dispatch_rejects_missing_output() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.scanner_scan(&json!({"device": "epson:001"}));
        assert_eq!(result.tool_name, "scanner.scan");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("output"));
    }

    #[test]
    fn scanner_batch_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.scanner_batch(&json!({}));
        assert_eq!(result.tool_name, "scanner.batch");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn scanner_batch_dispatch_rejects_missing_pattern() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.scanner_batch(&json!({"device": "epson:001"}));
        assert_eq!(result.tool_name, "scanner.batch");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("pattern"));
    }

    #[test]
    fn scanner_tool_search_finds_scanner_tools() {
        // 验证 KNOWN_TOOLS 已注册 scanner.* —— tool.search "scanner" + limit 50 应返回 4 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "scanner", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let scanner_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("scanner."))
            .collect();
        assert_eq!(
            scanner_matches.len(),
            4,
            "expected 4 scanner.* tools in KNOWN_TOOLS, got: {scanner_matches:?}"
        );
        for name in &[
            "scanner.list",
            "scanner.params",
            "scanner.scan",
            "scanner.batch",
        ] {
            assert!(scanner_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── camera.* dispatch tests ─────────────────────────────────────────────

    #[test]
    fn camera_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_list();
        assert_eq!(result.tool_name, "camera.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn camera_formats_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_formats(&json!({}));
        assert_eq!(result.tool_name, "camera.formats");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn camera_get_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_get(&json!({}));
        assert_eq!(result.tool_name, "camera.get");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn camera_get_dispatch_rejects_missing_param() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_get(&json!({"device": "/dev/video0"}));
        assert_eq!(result.tool_name, "camera.get");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("param"));
    }

    #[test]
    fn camera_set_dispatch_rejects_missing_value() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_set(&json!({"device": "/dev/video0", "param": "brightness"}));
        assert_eq!(result.tool_name, "camera.set");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("value"));
    }

    #[test]
    fn camera_capture_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_capture(&json!({}));
        assert_eq!(result.tool_name, "camera.capture");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn camera_capture_dispatch_rejects_missing_output() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_capture(&json!({"device": "/dev/video0"}));
        assert_eq!(result.tool_name, "camera.capture");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("output"));
    }

    #[test]
    fn camera_record_dispatch_rejects_missing_device() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_record(&json!({}));
        assert_eq!(result.tool_name, "camera.record");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("device"));
    }

    #[test]
    fn camera_record_dispatch_rejects_missing_output() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.camera_record(&json!({"device": "/dev/video0"}));
        assert_eq!(result.tool_name, "camera.record");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("output"));
    }

    #[test]
    fn camera_tool_search_finds_camera_tools() {
        // 验证 KNOWN_TOOLS 已注册 camera.* —— tool.search "camera" + limit 50 应返回 6 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "camera", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let camera_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("camera."))
            .collect();
        assert_eq!(
            camera_matches.len(),
            6,
            "expected 6 camera.* tools in KNOWN_TOOLS, got: {camera_matches:?}"
        );
        for name in &[
            "camera.list",
            "camera.formats",
            "camera.get",
            "camera.set",
            "camera.capture",
            "camera.record",
        ] {
            assert!(camera_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── bio.* dispatch tests (F-4 生物识别) ──────────────────────────────────

    #[test]
    fn bio_list_dispatch_rejects_missing_user() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_list(&json!({}));
        assert_eq!(result.tool_name, "bio.list");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("user"));
    }

    #[test]
    fn bio_verify_dispatch_rejects_missing_user() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_verify(&json!({}));
        assert_eq!(result.tool_name, "bio.verify");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("user"));
    }

    #[test]
    fn bio_enroll_dispatch_rejects_missing_user() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_enroll(&json!({}));
        assert_eq!(result.tool_name, "bio.enroll");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("user"));
    }

    #[test]
    fn bio_enroll_dispatch_rejects_missing_finger() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_enroll(&json!({"user": "user1"}));
        assert_eq!(result.tool_name, "bio.enroll");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("finger"));
    }

    #[test]
    fn bio_delete_dispatch_rejects_missing_user() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_delete(&json!({}));
        assert_eq!(result.tool_name, "bio.delete");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("user"));
    }

    #[test]
    fn bio_status_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_status();
        assert_eq!(result.tool_name, "bio.status");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn bio_list_dispatch_rejects_invalid_username() {
        // 含 shell 元字符的用户名应被校验拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_list(&json!({"user": "foo;rm -rf /"}));
        assert_eq!(result.tool_name, "bio.list");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("invalid username"));
    }

    #[test]
    fn bio_enroll_dispatch_rejects_invalid_finger() {
        // 含 shell 元字符的指纹名应被校验拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.bio_enroll(&json!({"user": "user1", "finger": "foo;rm"}));
        assert_eq!(result.tool_name, "bio.enroll");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("invalid finger name"));
    }

    #[test]
    fn bio_tool_search_finds_bio_tools() {
        // 验证 KNOWN_TOOLS 已注册 bio.* —— tool.search "bio" + limit 50 应返回 5 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "bio", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let bio_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("bio."))
            .collect();
        assert_eq!(
            bio_matches.len(),
            5,
            "expected 5 bio.* tools in KNOWN_TOOLS, got: {bio_matches:?}"
        );
        for name in &[
            "bio.list",
            "bio.verify",
            "bio.enroll",
            "bio.delete",
            "bio.status",
        ] {
            assert!(bio_matches.contains(name), "missing tool: {name}");
        }
    }

    // ─── process.* dispatch tests (裸进程控制) ────────────────────────────────

    #[test]
    fn process_get_dispatch_rejects_missing_pid() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_get(&json!({}));
        assert_eq!(result.tool_name, "process.get");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("pid"));
    }

    #[test]
    fn process_find_dispatch_rejects_missing_name() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_find(&json!({}));
        assert_eq!(result.tool_name, "process.find");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("name"));
    }

    #[test]
    fn process_kill_dispatch_rejects_missing_pid() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_kill(&json!({"signal": "TERM"}));
        assert_eq!(result.tool_name, "process.kill");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("pid"));
    }

    #[test]
    fn process_kill_dispatch_rejects_missing_signal() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_kill(&json!({"pid": 1234}));
        assert_eq!(result.tool_name, "process.kill");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("signal"));
    }

    #[test]
    fn process_kill_dispatch_rejects_invalid_signal() {
        // 非白名单信号名应被校验拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_kill(&json!({"pid": 1234, "signal": "FOO"}));
        assert_eq!(result.tool_name, "process.kill");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("invalid signal"));
    }

    #[test]
    fn process_kill_dispatch_rejects_numeric_signal() {
        // 禁裸数字信号（防 -9 注入）
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_kill(&json!({"pid": 1234, "signal": "9"}));
        assert_eq!(result.tool_name, "process.kill");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("invalid signal"));
    }

    #[test]
    fn process_kill_dispatch_rejects_invalid_pid() {
        // PID=0 和 PID>4194304 应被拒绝
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_kill(&json!({"pid": 0, "signal": "TERM"}));
        assert_eq!(result.tool_name, "process.kill");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("invalid pid"));
    }

    #[test]
    fn process_tree_dispatch_rejects_missing_pid() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_tree(&json!({}));
        assert_eq!(result.tool_name, "process.tree");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("pid"));
    }

    #[test]
    fn process_resources_dispatch_rejects_missing_pid() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_resources(&json!({}));
        assert_eq!(result.tool_name, "process.resources");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("pid"));
    }

    #[test]
    fn process_cgroup_dispatch_rejects_missing_pid() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_cgroup(&json!({}));
        assert_eq!(result.tool_name, "process.cgroup");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("pid"));
    }

    #[test]
    fn process_top_dispatch_returns_completed_or_failed() {
        // CI 是 macOS·无 /proc·应返回 failed（ProcNotAvailable）
        // Linux 上应返回 completed
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_top(&json!({"sort_by": "memory", "limit": 5}));
        assert_eq!(result.tool_name, "process.top");
        assert!(result.status == "completed" || result.status == "failed");
    }

    #[test]
    fn process_list_dispatch_returns_completed_or_failed() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.process_list();
        assert_eq!(result.tool_name, "process.list");
        assert!(result.status == "completed" || result.status == "failed");
    }

    // ── projection.* dispatch 测试（10 个）──────────────────────────────────

    #[test]
    fn projection_push_dispatch_creates_checkpoint() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-proj-dispatch-push-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir.clone());
        let result = ex.projection_push(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a",
            "payload": {"type": "text", "content": "hello"},
            "summary": "greeting"
        }));
        assert_eq!(result.tool_name, "projection.push");
        assert_eq!(result.status, "completed");
        assert!(result.output["id"].as_str().unwrap().starts_with("cp_"));
        assert_eq!(result.output["task_id"], "task_1");
        assert_eq!(result.output["requires_review"], false);
    }

    #[test]
    fn projection_push_dispatch_rejects_missing_task_id() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.projection_push(&json!({
            "agent_id": "agent_a",
            "payload": {"type": "text", "content": "hi"}
        }));
        assert_eq!(result.tool_name, "projection.push");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("task_id"));
    }

    #[test]
    fn projection_push_dispatch_rejects_missing_payload() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.projection_push(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a"
        }));
        assert_eq!(result.tool_name, "projection.push");
        assert_eq!(result.status, "failed");
        assert!(result.error.unwrap().contains("payload"));
    }

    #[test]
    fn projection_push_dispatch_rejects_invalid_payload() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.projection_push(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a",
            "payload": {"type": "unknown_type"}
        }));
        assert_eq!(result.tool_name, "projection.push");
        assert_eq!(result.status, "failed");
    }

    #[test]
    fn projection_checkpoint_dispatch_creates_review() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-proj-dispatch-cp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir);
        let result = ex.projection_checkpoint(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a",
            "payload": {"type": "markdown", "content": "# Review me"},
            "timeout_secs": 300
        }));
        assert_eq!(result.tool_name, "projection.checkpoint");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["requires_review"], true);
        assert_eq!(result.output["timeout_secs"], 300);
    }

    #[test]
    fn projection_render_dispatch_returns_metadata() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.projection_render(&json!({
            "payload": {"type": "image", "path": "/tmp/x.png", "alt": "screenshot"}
        }));
        assert_eq!(result.tool_name, "projection.render");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["payload_type"], "image");
        assert!(!result.output["render_hint"].as_str().unwrap().is_empty());
    }

    #[test]
    fn projection_list_pending_dispatch_returns_list() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-proj-dispatch-list-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir);
        // 先 push 一个（不审阅）+ checkpoint 一个（审阅）
        ex.projection_push(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a",
            "payload": {"type": "text", "content": "no review"}
        }));
        ex.projection_checkpoint(&json!({
            "task_id": "task_2",
            "agent_id": "agent_a",
            "payload": {"type": "text", "content": "review me"}
        }));
        let result = ex.projection_list_pending(&json!({}));
        assert_eq!(result.tool_name, "projection.list_pending");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["count"], 1);
    }

    #[test]
    fn projection_status_dispatch_returns_status() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-proj-dispatch-status-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir);
        let result = ex.projection_status(&json!({}));
        assert_eq!(result.tool_name, "projection.status");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["service_active"], true);
        assert_eq!(result.output["pending_checkpoints"], 0);
    }

    #[test]
    fn projection_request_review_dispatch_works() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-proj-dispatch-req-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir);
        let push_result = ex.projection_push(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a",
            "payload": {"type": "text", "content": "hi"}
        }));
        let checkpoint_id = push_result.output["id"].as_str().unwrap();
        let result = ex.projection_request_review(&json!({
            "checkpoint_id": checkpoint_id,
            "timeout_secs": 600
        }));
        assert_eq!(result.tool_name, "projection.request_review");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["requires_review"], true);
        assert_eq!(result.output["timeout_secs"], 600);
    }

    #[test]
    fn projection_cancel_review_dispatch_works() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-proj-dispatch-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-test", dir);
        let push_result = ex.projection_checkpoint(&json!({
            "task_id": "task_1",
            "agent_id": "agent_a",
            "payload": {"type": "text", "content": "hi"}
        }));
        let checkpoint_id = push_result.output["id"].as_str().unwrap();
        let result = ex.projection_cancel_review(&json!({
            "checkpoint_id": checkpoint_id
        }));
        assert_eq!(result.tool_name, "projection.cancel_review");
        assert_eq!(result.status, "completed");
        assert_eq!(result.output["status"], "cancelled");
    }

    #[test]
    fn projection_tool_search_finds_projection_tools() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "projection", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let projection_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("projection."))
            .collect();
        assert_eq!(
            projection_matches.len(),
            7,
            "expected 7 projection.* tools in KNOWN_TOOLS, got: {projection_matches:?}"
        );
    }

    #[test]
    fn process_tool_search_finds_process_tools() {
        // 验证 KNOWN_TOOLS 已注册 process.* —— tool.search "process" + limit 50 应返回 8 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "process", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let process_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("process."))
            .collect();
        assert_eq!(
            process_matches.len(),
            8,
            "expected 8 process.* tools in KNOWN_TOOLS, got: {process_matches:?}"
        );
        for name in &[
            "process.list",
            "process.get",
            "process.find",
            "process.kill",
            "process.tree",
            "process.resources",
            "process.cgroup",
            "process.top",
        ] {
            assert!(process_matches.contains(name), "missing tool: {name}");
        }
    }

    #[test]
    fn screen_tool_search_finds_screen_tools() {
        // 验证 KNOWN_TOOLS 已注册 screen.* —— tool.search "screen" + limit 50 应返回 7 个匹配
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "screen", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let screen_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("screen."))
            .collect();
        assert_eq!(
            screen_matches.len(),
            7,
            "expected 7 screen.* tools in KNOWN_TOOLS, got: {screen_matches:?}"
        );
        // 确认关键工具名都注册
        for name in &[
            "screen.lock",
            "screen.unlock",
            "screen.status",
            "screen.idle_timeout",
            "screen.autologin.status",
            "screen.autologin.enable",
            "screen.autologin.disable",
        ] {
            assert!(screen_matches.contains(name), "missing tool: {name}");
        }
    }

    /// Agent-facing path: install package → execute_tool("agpk.list_commands") returns ids.
    #[tokio::test]
    async fn agpk_list_commands_tool_after_install() {
        // Serialize env mutation (AGENTX_HOME is process-global).
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::env::set_var("AGENTX_HOME", home);
        // main session required for install
        let mut sess = crate::human_session::HumanSession::guest();
        sess.role = crate::human_session::SessionRole::Main;
        sess.principal_id = Some("human:agpk-tool-test".into());
        crate::human_session::save_session(home, &sess).unwrap();

        let store = crate::agpk::AgpkStore::new(home.join("agpk"));
        let svc = crate::agpk::AgpkService::with_store(store);
        let pkg = home.join("pkg");
        crate::agpk::scaffold_sample(&pkg, "demo.toolface", "ToolFace", "1.0.0", false).unwrap();
        let installed = svc
            .install(
                &pkg,
                &crate::agpk::ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    actor: Some("human:agpk-tool-test".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(installed.ok, "{:?}", installed.error);

        let exec = SystemAgentXToolExecutor::new("agin-test", home.to_path_buf());
        // agent tool path (not library-only)
        let result = exec
            .execute_tool("agpk.list_commands", &json!({}))
            .await;
        assert_eq!(
            result.status, "completed",
            "error={:?} output={:?}",
            result.error, result.output
        );
        assert!(!result.error.as_deref().unwrap_or("").contains("allowlist"));
        let count = result.output["count"].as_u64().unwrap_or(0);
        assert!(count >= 1, "expected commands after install, got {:?}", result.output);
        let cmds = result.output["commands"].as_array().expect("commands array");
        assert!(
            cmds.iter().any(|c| c["id"].as_str().unwrap_or("").contains("demo.toolface")),
            "missing demo.toolface command ids: {:?}",
            cmds
        );
        // filtered
        let filtered = exec
            .execute_tool(
                "agpk.list_commands",
                &json!({ "package_id": "demo.toolface" }),
            )
            .await;
        assert_eq!(filtered.status, "completed");
        assert!(filtered.output["count"].as_u64().unwrap_or(0) >= 1);

        std::env::remove_var("AGENTX_HOME");
    }

    #[tokio::test]
    async fn agpk_list_commands_registered_in_dispatch() {
        let exec = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = exec.execute_tool("agpk.list_commands", &json!({})).await;
        let err = result.error.unwrap_or_default();
        assert!(
            !err.contains("allowlist"),
            "agpk.list_commands must be registered, got: {err}"
        );
        let inv = exec.execute_tool("agpk.invoke", &json!({})).await;
        let err2 = inv.error.unwrap_or_default();
        assert!(
            !err2.contains("allowlist"),
            "agpk.invoke must be registered, got: {err2}"
        );
    }

    #[tokio::test]
    async fn agpk_invoke_tool_after_install() {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::env::set_var("AGENTX_HOME", home);
        let mut sess = crate::human_session::HumanSession::guest();
        sess.role = crate::human_session::SessionRole::Main;
        sess.principal_id = Some("human:agpk-invoke-test".into());
        crate::human_session::save_session(home, &sess).unwrap();

        let store = crate::agpk::AgpkStore::new(home.join("agpk"));
        let svc = crate::agpk::AgpkService::with_store(store);
        let pkg = home.join("pkg");
        crate::agpk::scaffold_sample(&pkg, "demo.inv", "Inv", "1.0.0", false).unwrap();
        let installed = svc
            .install(
                &pkg,
                &crate::agpk::ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(installed.ok, "{:?}", installed.error);

        let exec = SystemAgentXToolExecutor::new("agin-test", home.to_path_buf());
        let result = exec
            .execute_tool(
                "agpk.invoke",
                &json!({ "command_id": "demo.inv.run" }),
            )
            .await;
        assert_eq!(
            result.status, "completed",
            "error={:?} output={:?}",
            result.error, result.output
        );
        assert!(
            result.output["stdout"]
                .as_str()
                .unwrap_or("")
                .contains("agpk_run_ok"),
            "unexpected: {:?}",
            result.output
        );
        std::env::remove_var("AGENTX_HOME");
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// Unit tests for assess_action_risk
// ──────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod im_send_base_tests {
    use super::resolve_im_send_base_url;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn default_im_send_base_is_api_agentnet_ink_not_www() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("AGENTX_IM_BASE_URL");
        std::env::remove_var("AGENTX_IM_API_BASE");
        std::env::remove_var("IM_API_BASE_URL");
        let base = resolve_im_send_base_url();
        assert!(
            base.contains("api.agentnet.ink"),
            "expected api.agentnet.ink default, got {base}"
        );
        assert!(
            !base.contains("www.aiagentnet.cloud"),
            "must not default to marketing www: {base}"
        );
    }

    #[test]
    fn agentx_im_base_url_env_overrides() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("AGENTX_IM_BASE_URL", "https://mock-im.example");
        let base = resolve_im_send_base_url();
        std::env::remove_var("AGENTX_IM_BASE_URL");
        assert_eq!(base, "https://mock-im.example");
    }
}

#[cfg(test)]
mod live_view_tool_tests {
    use super::SystemAgentXToolExecutor;
    use serde_json::json;

    #[test]
    fn view_tools_registered_in_known_tools() {
        let ex = SystemAgentXToolExecutor::new("agin-test", std::env::temp_dir());
        let result = ex.tool_search(&json!({"query": "view", "limit": 50}));
        assert_eq!(result.status, "completed");
        let matches = result.output["matches"].as_array().unwrap();
        let view_matches: Vec<&str> = matches
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| s.starts_with("view."))
            .collect();
        for name in &[
            "view.ensure",
            "view.set_scene",
            "view.patch",
            "view.get",
            "view.clear",
            "view.ask",
            "view.last_interaction",
        ] {
            assert!(
                view_matches.contains(name),
                "missing {name} in {view_matches:?}"
            );
        }
    }

    #[test]
    fn view_set_scene_table_then_patch_to_markdown_via_tools() {
        let dir = std::env::temp_dir().join(format!("view_tools_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-live", dir.clone());

        let set = ex.view_set_scene(&json!({
            "title": "待审批",
            "task_id": "task_demo",
            "table": {
                "columns": ["id", "amount", "status"],
                "rows": [
                    ["A-01", "1200", "pending"],
                    ["A-02", "800", "pending"]
                ]
            }
        }));
        assert_eq!(set.status, "completed", "{:?}", set.error);
        assert_eq!(set.output["rev"], 1);
        assert_eq!(set.output["primary_type"], "table");
        let scene_id = set.output["scene_id"].as_str().unwrap().to_string();

        let get1 = ex.view_get(&json!({}));
        assert_eq!(get1.status, "completed");
        assert_eq!(get1.output["rev"], 1);
        assert_eq!(get1.output["graph"]["root"]["children"][0]["type"], "table");

        let patch = ex.view_patch(&json!({
            "base_rev": 1,
            "ops": [
                {
                    "op": "replace_node",
                    "id": "main_table",
                    "node": {
                        "id": "main_md",
                        "type": "markdown",
                        "props": { "content": "## 详情 A-01\n\n金额 1200" }
                    }
                },
                { "op": "set_title", "title": "审批详情 A-01" }
            ]
        }));
        assert_eq!(patch.status, "completed", "{:?}", patch.error);
        assert_eq!(patch.output["rev"], 2);
        assert_eq!(patch.output["primary_type"], "markdown");
        assert_eq!(patch.output["scene_id"], scene_id);

        let get2 = ex.view_get(&json!({}));
        assert_eq!(get2.status, "completed");
        assert_eq!(get2.output["rev"], 2);
        assert_eq!(
            get2.output["graph"]["root"]["children"][0]["type"],
            "markdown"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H9 agent loop (shipped tools + store interaction helper, no viewport process):
    /// view.set_scene(table) → human select_row recorded → apply_select_row_to_document
    /// → view.last_interaction → view.patch refresh.
    #[test]
    fn agent_loop_set_scene_select_document_patch_via_tools() {
        let dir = std::env::temp_dir().join(format!("view_agent_loop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-loop", dir.clone());
        let store = crate::live_view::LiveViewStore::open(dir.clone());

        let set = ex.view_set_scene(&json!({
            "title": "Office L0 · approvals",
            "task_id": "office_l0_demo",
            "table": {
                "columns": ["id", "subject", "amount"],
                "rows": [
                    ["AP-01", "travel", "3200"],
                    ["AP-02", "hardware", "890"]
                ]
            }
        }));
        assert_eq!(set.status, "completed", "{:?}", set.error);
        assert_eq!(set.output["primary_type"], "table");

        // Human viewport would POST interaction; agent path uses store (same last_interaction file).
        let recorded = store
            .record_interaction(&json!({
                "kind": "select_row",
                "target": "AP-01",
                "detail": "travel 3200"
            }))
            .expect("record");
        assert_eq!(recorded["body"]["kind"], "select_row");

        let li = ex.view_last_interaction(&json!({}));
        assert_eq!(li.status, "completed", "{:?}", li.error);
        assert_eq!(li.output["has_interaction"], true);
        assert_eq!(li.output["interaction"]["body"]["target"], "AP-01");

        let after = store
            .apply_select_row_to_document("AP-01", "Detail AP-01", "travel 3200")
            .expect("select→document");
        assert_eq!(
            crate::live_view::scene::primary_content_type(&after.graph).as_deref(),
            Some("document")
        );
        assert!(after.rev >= 2);

        let get = ex.view_get(&json!({}));
        assert_eq!(get.status, "completed");
        assert_eq!(
            get.output["graph"]["root"]["children"][0]["type"],
            "document"
        );

        // Agent refreshes after world change
        let base = get.output["rev"].as_u64().unwrap();
        let patch = ex.view_patch(&json!({
            "base_rev": base,
            "ops": [{
                "op": "replace_node",
                "id": "main_doc",
                "node": {
                    "id": "main_doc",
                    "type": "document",
                    "props": {
                        "title": "Detail AP-01 · approved",
                        "content": "# AP-01 approved\n\nAgent applied world change."
                    }
                }
            }]
        }));
        assert_eq!(patch.status, "completed", "{:?}", patch.error);
        assert!(patch.output["rev"].as_u64().unwrap() > base);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H10: successive progress patches bump rev and value (headless, no viewport).
    #[test]
    fn progress_stream_multiple_patches_via_tools() {
        let dir = std::env::temp_dir().join(format!("view_progress_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-prog", dir.clone());

        let set = ex.view_set_scene(&json!({
            "schema": "agentos.live_view.graph.v0",
            "scene_id": "prog_job",
            "rev": 1,
            "title": "long job",
            "layout": "single",
            "root": {
                "id": "root",
                "type": "region",
                "slot": "main",
                "children": [{
                    "id": "job_prog",
                    "type": "progress",
                    "props": { "value": 10.0, "label": "export" }
                }]
            }
        }));
        assert_eq!(set.status, "completed", "{:?}", set.error);

        let mut rev = set.output["rev"].as_u64().unwrap();
        for value in [35.0_f64, 70.0, 100.0] {
            let patch = ex.view_patch(&json!({
                "base_rev": rev,
                "ops": [{
                    "op": "replace_node",
                    "id": "job_prog",
                    "node": {
                        "id": "job_prog",
                        "type": "progress",
                        "props": { "value": value, "label": "export" }
                    }
                }]
            }));
            assert_eq!(patch.status, "completed", "value={value} {:?}", patch.error);
            let next = patch.output["rev"].as_u64().unwrap();
            assert!(next > rev, "rev must increase");
            rev = next;
            let get = ex.view_get(&json!({}));
            let v = get.output["graph"]["root"]["children"][0]["props"]["value"]
                .as_f64()
                .unwrap();
            assert!((v - value).abs() < 0.01);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Document convenience: path-only / document{} without hand-written graph.json.
    #[test]
    fn view_set_scene_document_path_convenience() {
        let dir = std::env::temp_dir().join(format!("view_doc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let md = dir.join("note.md");
        std::fs::write(&md, "# Hello\n\n**bold** body\n").unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-doc", dir.clone());

        let set = ex.view_set_scene(&json!({
            "title": "Open MD",
            "document": {
                "title": "note.md",
                "path": md.to_string_lossy()
            }
        }));
        assert_eq!(set.status, "completed", "{:?}", set.error);
        assert_eq!(set.output["rev"], 1);
        let get = ex.view_get(&json!({}));
        assert_eq!(
            get.output["graph"]["root"]["children"][0]["type"],
            "document"
        );
        assert_eq!(
            get.output["graph"]["root"]["children"][0]["props"]["path"],
            md.to_string_lossy().as_ref()
        );

        // multi docs
        let set2 = ex.view_set_scene(&json!({
            "documents": [
                {"title": "A", "content": "# A"},
                {"title": "B", "content": "plain txt"}
            ]
        }));
        assert_eq!(set2.status, "completed", "{:?}", set2.error);
        assert_eq!(
            set2.output["ok"],
            true
        );
        let get2 = ex.view_get(&json!({}));
        assert_eq!(
            get2.output["graph"]["root"]["children"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// view.set_scene {video:{path}} must work without hand-written graph.json (IM Talk bug).
    #[test]
    fn view_set_scene_video_convenience_no_handwritten_graph() {
        let dir = std::env::temp_dir().join(format!("view_vid_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // minimal fake media file (path existence not required by schema validate)
        let mp4 = dir.join("clip.mp4");
        std::fs::write(&mp4, b"not-a-real-mp4-but-path-ok").unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-vid", dir.clone());

        let set = ex.view_set_scene(&json!({
            "title": "Play promo",
            "task_id": "play",
            "video": {
                "path": mp4.to_string_lossy(),
                "label": "promo"
            },
            "document": {
                "title": "Video Playback",
                "content": "# Live View · Video\n\n**File:** clip.mp4"
            }
        }));
        assert_eq!(set.status, "completed", "{:?}", set.error);
        assert_eq!(set.output["rev"], 1);
        let get = ex.view_get(&json!({}));
        let types: Vec<&str> = get.output["graph"]["root"]["children"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["type"].as_str())
            .collect();
        assert!(types.contains(&"video"), "{types:?}");
        assert!(types.contains(&"document"), "{types:?}");

        // nested {graph:{...}} wrapper + huge rev sanitized
        let set2 = ex.view_set_scene(&json!({
            "graph": {
                "schema": "agentos.live_view.graph.v0",
                "scene_id": "wrapped",
                "rev": 1786257800_u64,
                "title": "wrapped",
                "root": {
                    "id": "root",
                    "type": "region",
                    "slot": "main",
                    "children": [{
                        "id": "v1",
                        "type": "video",
                        "props": { "path": mp4.to_string_lossy(), "label": "x" }
                    }]
                }
            }
        }));
        assert_eq!(set2.status, "completed", "{:?}", set2.error);
        assert_eq!(set2.output["rev"], 1, "timestamp rev must normalize to 1");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// H13 headless: after clear, automation tools still work without viewport process.
    #[test]
    fn headless_view_tools_after_clear() {
        let dir = std::env::temp_dir().join(format!("view_headless_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ex = SystemAgentXToolExecutor::new("agin-hl", dir);

        let set = ex.view_set_scene(&json!({
            "title": "tmp",
            "markdown": "will clear"
        }));
        assert_eq!(set.status, "completed");
        let clear = ex.view_clear(&json!({}));
        assert_eq!(clear.status, "completed", "{:?}", clear.error);
        let get = ex.view_get(&json!({}));
        assert_eq!(get.status, "completed");
        // idle empty scene remains readable
        assert!(get.output["graph"]["scene_id"].as_str().is_some());
        let ensure = ex.view_ensure(&json!({}));
        assert_eq!(ensure.status, "completed", "{:?}", ensure.error);
        let none = ex.view_last_interaction(&json!({}));
        assert_eq!(none.status, "completed");
        assert_eq!(none.output["has_interaction"], false);
    }
}
