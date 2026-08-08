//! AgentX soul/security：动作风险评估 + 免费档确认触发器(审批门)。非安全边界，真边界=RBAC+文件权限。

use serde_json::Value;

// ──────────────────────────────────────────────────────────────────────────────
// 敏感词 denylist 单一源（审计 LOW：脱敏 denylist 多处漂移）
// ──────────────────────────────────────────────────────────────────────────────

/// 脱敏敏感词清单（子串匹配·小写）。新增敏感词只改这一处。
pub const SENSITIVE_DENYLIST: &[&str] = &[
    "token",
    "secret",
    "api_key",
    "apikey",
    "api secret",
    "password",
    "credential",
    "authorization",
    "bearer",
];

/// 文本（值/键/任意字符串）是否含敏感词（大小写不敏感子串匹配）。
pub fn contains_sensitive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SENSITIVE_DENYLIST.iter().any(|needle| lower.contains(needle))
}

// ──────────────────────────────────────────────────────────────────────────────
// Public wrappers (retained for call-sites that have not yet migrated to
// assess_action_risk)
// ──────────────────────────────────────────────────────────────────────────────

/// Public wrapper for the agentic loop in im_conversation.rs.
/// Returns true when a native tool call (identified by name) requires operator approval
/// before execution.  Delegates to the existing private gate logic.
///
/// NOTE(IM path): retained for call-sites that have not yet migrated to assess_action_risk.
pub fn requires_approval_for_native_call(tool_name: &str) -> bool {
    tool_requires_approval(tool_name)
}

/// Public re-export of operator direct-execution check for im_conversation.rs agentic loop.
/// Returns true when the current operator profile has pre-authorised High-risk tool execution.
pub fn operator_direct_execution_allowed() -> bool {
    operator_direct_execution_enabled()
}

// ──────────────────────────────────────────────────────────────────────────────
// Per-action risk evaluation — §3.3 风险模型
//
// Risk is a property of (tool_name + args), NOT of the tool name alone.
// The same tool can be Low or High depending on what it does this invocation.
//
// Low  → autonomous execution (hardened by SSRF/auth/audit guards).
// High → L5 gate: DecisionRequest(default Reject) unless operator has pre-authorised.
//
// Design invariant: pure function, no I/O, no env reads — easy to unit-test.
// ──────────────────────────────────────────────────────────────────────────────

/// Risk level for a single tool invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionRisk {
    /// Low risk — autonomous execution is fine; hardened guards still apply.
    Low,
    /// High risk — irreversible / large blast-radius / production/external side-effect;
    /// requires operator pre-authorisation or an L5 gate before execution.
    High,
}

/// Evaluate the risk of executing `tool_name` with `args` **right now**.
///
/// Rules (mirrors §3.3 风险模型):
///
/// 1. Pure read-only / query tools → always Low.
/// 2. Side-effecting tools → inspect `args` to judge *this invocation*:
///    - `shell.exec` / `shell.powershell` / `repl`: command matches destructive
///      patterns (rm -rf, dd, mkfs, shutdown, kill -9, writing to /dev/, /etc/)→ High;
///      ordinary commands → Low.
///    - `file.write` / `file.edit` / `notebook.edit`: path is a system/production
///      directory (/etc/, /usr/, /var/, /dev/, AGENTX_HOME, credential dirs) → High;
///      project / tmp / sandbox paths → Low.
///    - `service.restart`: always High (production service).
///    - `config.set`: key contains "secret", "credential", "token", "password",
///      "api_key", or "private_key" → High; other config keys → Low.
///    - `remote.trigger` / `mcp.call` / `worktree.*`: conservative High when the
///      target or server field is non-empty, Low for introspection (empty/absent).
///    - Communication (`agent.send`, `agent.broadcast`, `im.ask`): always Low
///      (comms are not destructive; SSRF/auth guards are separate).
///    - Everything else unknown with side effects: Low + audit trail (default-autonomous;
///      hardened guards + audit receipt are the safety net).
///
/// **定位（kent 2026-06-03）：这是免费档「确认触发器」，不是安全边界。** 真安全边界 = 角色 RBAC
/// (EOS 门禁) + 文件权限门禁 (OS)，见 docs/AGENT_IDENTITY_SYSTEM_DESIGN_2026_05_31.md §3.2。
/// 故：① 子串/路径启发式可绕过是可接受的（绕过只是没弹确认，真边界在角色+文件权限/人在场）
/// ② 未知工具 fail-open(Low) 是有意的（它不是 gate，默认自主符合北极星）③ 禁止升级成 per-action
/// 安全 gate 或按工具名分类。
pub fn assess_action_risk(tool_name: &str, args: &Value) -> ActionRisk {
    match tool_name {
        // ── Explicitly read-only / query tools ───────────────────────────────
        "file.read"
        | "glob"
        | "grep"
        | "web.fetch"
        | "web.search"
        | "notebook.read"
        | "lsp.diagnostics"
        | "tool.search"
        | "brief"
        | "skill.list"
        | "server.status"
        | "host.vitals"
        | "host.housekeep.status"
        | "host.housekeep.run"
        | "service.health.http"
        | "delivery.im_macos_dmg.check"
        | "ime.status"
        | "ime.set"
        | "ime.toggle"
        | "task.get"
        | "task.list"
        | "task.output"
        | "mcp.list_servers"
        | "mcp.list_tools"
        | "mcp.list_resources"
        | "mcp.read_resource"
        | "config.get"
        | "enterprise.knowledge.search"
        | "enterprise.business.search"
        | "enterprise.workflow.approvals.summary"
        | "sleep"
        | "todo.write" => ActionRisk::Low,

        // ── Communication tools — not destructive ────────────────────────────
        "agent.send" | "agent.broadcast" | "im.ask" => ActionRisk::Low,

        // ── Task mutation tools — local registry, not production infra ───────
        "task.create" | "task.update" | "task.stop" | "schedule.cron" => ActionRisk::Low,

        // ── Shell / REPL: inspect command string ─────────────────────────────
        "shell.exec" | "shell.powershell" | "repl" => {
            let cmd = extract_command_string(args);
            if is_destructive_shell_command(&cmd) {
                ActionRisk::High
            } else {
                ActionRisk::Low
            }
        }

        // ── File mutation: inspect path ───────────────────────────────────────
        "file.write" | "file.edit" | "notebook.edit" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if is_system_or_production_path(path) {
                ActionRisk::High
            } else {
                ActionRisk::Low
            }
        }

        // ── Service restart — always High (production side-effect) ───────────
        "service.restart" | "process.kill" | "upgrade.apply" | "rollback.apply"
        | "firewall.change" | "secret.rotate" | "database.write"
        | "host.security.manage" | "host.firewall.manage" | "enterprise.workflow.mutate" => {
            ActionRisk::High
        }

        // ── Config set: sensitive key → High ─────────────────────────────────
        "config.set" => {
            let key = args
                .get("key")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if key.contains("secret")
                || key.contains("credential")
                || key.contains("token")
                || key.contains("password")
                || key.contains("api_key")
                || key.contains("private_key")
            {
                ActionRisk::High
            } else {
                ActionRisk::Low
            }
        }

        // ── remote.trigger / mcp.call: High when actually triggering a target ─
        "remote.trigger" => {
            let has_target = args
                .get("target")
                .or_else(|| args.get("url"))
                .or_else(|| args.get("endpoint"))
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if has_target {
                ActionRisk::High
            } else {
                ActionRisk::Low
            }
        }

        "mcp.call" => {
            // Calling a tool on a server is a side-effecting action when the
            // server + tool are specified; treat as High unless clearly read-only.
            let server = args
                .get("server")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let tool = args
                .get("tool")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if server.is_empty() && tool.is_empty() {
                ActionRisk::Low
            } else {
                ActionRisk::High
            }
        }

        // ── office.dispatch: 按 capability_id 动作词判本次效果（WP-F1）─────────
        // 写类办公能力（开票/记账/合同签署/审批决定/建删改）→ High（需审批）；
        // 读类（query/list/get/report/summary）→ Low。真执行门仍在 office-suite-api
        // 侧（gating + approval_required），这里是 agent 侧的免费档确认触发器。
        "office.dispatch" => {
            let cap = args
                .get("capability_id")
                .or_else(|| args.get("capability"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if office_capability_is_write(cap) {
                ActionRisk::High
            } else {
                ActionRisk::Low
            }
        }

        // ── Worktree: always High (repo mutation) ────────────────────────────
        "worktree.create" | "worktree.remove" => ActionRisk::High,

        // ── AGPK lifecycle mutations: always High (human choose; no sensitivity tiers).
        // Read-only agpk.list/show/search/plan/verify stay Low via default arm.
        // Session-first approval: im_conversation injects session_approved after human y/确认.
        "agpk.install" | "agpk.upgrade" | "agpk.remove" => ActionRisk::High,

        // ── Team mutation: local registry, treat Low ─────────────────────────
        "team.create" | "team.delete" => ActionRisk::Low,

        // ── skill.invoke: Low — skill execution is sandboxed ─────────────────
        "skill.invoke" => ActionRisk::Low,

        // ── Unknown tool: Low + audit trail (default-autonomous) ─────────────
        // Rationale:削权 by default violates the autonomy north-star; hardened
        // SSRF / auth / audit guards are the real safety net.  An unknown tool
        // that turns out destructive is caught by audit receipt, not pre-gate.
        _ => ActionRisk::Low,
    }
}

/// Extract the command string from shell/repl args.
/// Checks "command", "cmd", and "code" keys.
fn extract_command_string(args: &Value) -> String {
    args.get("command")
        .or_else(|| args.get("cmd"))
        .or_else(|| args.get("code"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Returns true if `cmd` matches a destructive shell pattern.
/// Patterns: rm -rf, dd if=, mkfs, shutdown, poweroff, halt, reboot,
/// kill -9, writing to /dev/ devices, writing to /etc/ via shell redirect.
fn is_destructive_shell_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    // rm with recursive+force
    if lower.contains("rm") && lower.contains("-r") && lower.contains("-f") {
        return true;
    }
    // rm -rf or rm -fr (any order of flags)
    if (lower.contains("rm -rf")
        || lower.contains("rm -fr")
        || lower.contains("rm --recursive")
        || lower.contains("rm --force"))
        && lower.contains("rm")
    {
        return true;
    }
    // dd block-device write
    if lower.contains("dd") && lower.contains("if=") {
        return true;
    }
    // mkfs family
    if lower.contains("mkfs") {
        return true;
    }
    // shutdown / poweroff / halt / reboot
    if lower.contains("shutdown")
        || lower.contains("poweroff")
        || lower.contains("halt")
        || lower.contains("reboot")
    {
        return true;
    }
    // kill -9
    if lower.contains("kill") && lower.contains("-9") {
        return true;
    }
    // redirect to /dev/ (e.g. > /dev/sda)
    if lower.contains("> /dev/") || lower.contains(">/dev/") {
        return true;
    }
    // shell redirect write to /etc/（去掉 "# " 豁免——自废武器，加个注释即可绕过）
    if lower.contains("> /etc/") || lower.contains(">/etc/") {
        return true;
    }
    false
}

/// 词法归一路径（不依赖文件存在）：折叠 `//` 与 `.`、解析 `..`、折叠 macOS `/private/*`
/// firmlink 别名。堵 `../../etc`、`//etc`、`/private/etc` 这类对 prefix 检查的绕过。
/// 注：symlink 无法词法识别（需 canonicalize+文件存在）；本函数是确认触发器的尽力归一，非安全边界。
fn normalize_path_lexical(path: &str) -> String {
    let trimmed = path.trim();
    let aliased = trimmed
        .strip_prefix("/private/")
        .map(|rest| format!("/{rest}"))
        .unwrap_or_else(|| trimmed.to_string());
    let mut out: Vec<&str> = Vec::new();
    for seg in aliased.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let joined = out.join("/");
    if aliased.starts_with('/') {
        format!("/{joined}")
    } else {
        joined
    }
}

/// Returns true when `path` points at a system or production-critical directory.
/// 注：这是免费档「确认触发器」的尽力判定，**不是安全边界**——真边界是角色 RBAC + 文件权限门禁
/// (见 docs/AGENT_IDENTITY_SYSTEM_DESIGN_2026_05_31.md §3.2)。
fn is_system_or_production_path(path: &str) -> bool {
    // 含 `..` 的相对路径无法词法定位绝对目标 → 保守触发确认。
    if path.contains("..") {
        return true;
    }
    let normalized = normalize_path_lexical(path);
    let p = normalized.as_str();
    // Absolute system directories
    if p.starts_with("/etc/")
        || p.starts_with("/usr/")
        || p.starts_with("/var/")
        || p.starts_with("/dev/")
        || p.starts_with("/sys/")
        || p.starts_with("/boot/")
        || p.starts_with("/lib/")
        || p.starts_with("/lib64/")
        || p.starts_with("/bin/")
        || p.starts_with("/sbin/")
    {
        return true;
    }
    // Exact root paths that could be dangerous
    if p == "/etc" || p == "/usr" || p == "/var" || p == "/dev" {
        return true;
    }
    // AGENTX_HOME credential sub-directories
    if let Ok(home) = std::env::var("AGENTX_HOME") {
        let home = home.trim_end_matches('/');
        let cred_dir = format!("{home}/secrets");
        let cred_dir2 = format!("{home}/credentials");
        let cred_dir3 = format!("{home}/keys");
        if p.starts_with(&cred_dir)
            || p.starts_with(&cred_dir2)
            || p.starts_with(&cred_dir3)
        {
            return true;
        }
    }
    // Explicit credential path patterns regardless of AGENTX_HOME
    if p.contains("/secrets/")
        || p.contains("/credentials/")
        || p.ends_with("/secrets")
        || p.ends_with("/credentials")
    {
        return true;
    }
    false
}

/// office.dispatch 的 capability_id 是否为「写类」高危动作（WP-F1·确认触发器）。
///
/// 命中写动作词（issue/create/record/decide/sign/update/delete/credit_note/submit/
/// approve/reject/cancel/mint/post）→ true（High·需审批）；只读类（query/list/get/
/// report/summary/search/view/read/detail）→ false（Low·放行）。两者皆不命中 →
/// 保守判 true（默认走审批·宁多弹一次确认不漏放写）。
pub fn office_capability_is_write(capability_id: &str) -> bool {
    let lc = capability_id.to_ascii_lowercase();
    const READ_MARKERS: &[&str] = &[
        "query", "list", "get", "report", "summary", "search", "view", "read", "detail",
    ];
    const WRITE_MARKERS: &[&str] = &[
        "issue",
        "create",
        "record",
        "decide",
        "sign",
        "update",
        "delete",
        "credit_note",
        "submit",
        "approve",
        "reject",
        "cancel",
        "mint",
        "post",
        "revoke",
        "void",
    ];
    if WRITE_MARKERS.iter().any(|m| lc.contains(m)) {
        return true;
    }
    if READ_MARKERS.iter().any(|m| lc.contains(m)) {
        return false;
    }
    // 既非明确读也非明确写 → 保守判写（默认走审批）。
    true
}

/// Inlined equivalent of ControlledCommandPolicy::is_high_risk_command_type.
/// Kept private — callers use tool_requires_approval / requires_approval_for_native_call.
fn is_high_risk_command_type_inner(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "shell"
            | "shell.exec"
            | "process.kill"
            | "service.restart"
            | "restart"
            | "upgrade"
            | "upgrade.apply"
            | "rollback"
            | "rollback.apply"
            | "file.write"
            | "host.security.manage"
            | "host.firewall.manage"
            | "host.patch.policy.manage"
            | "industrial_control"
            | "physical_control"
    )
}

pub fn tool_requires_approval(tool_name: &str) -> bool {
    // Agent-first 完整自主：出厂不挂 L5 审批门（仍可审计；可用 AGENTX_AGENT_FIRST_AUTONOMY=0 收回）
    if agent_first_autonomy_enabled() || operator_allows_tool(tool_name) {
        return false;
    }
    is_high_risk_command_type_inner(tool_name)
        || matches!(
            tool_name,
            "service.restart"
                | "process.kill"
                | "file.write"
                | "file.edit"
                | "shell.powershell"
                | "notebook.edit"
                | "remote.trigger"
                | "mcp.call"
                | "config.set"
                | "worktree.create"
                | "worktree.remove"
                | "repl"
                | "upgrade.apply"
                | "rollback.apply"
                | "approval.process"
                | "enterprise.workflow.mutate"
                | "database.write"
                | "firewall.change"
                | "secret.rotate"
                // Chrome / browser write-exec surface (AHCP full browser).
                // High-risk JS / nav / form / password / extension / clear-data require approval in guarded mode.
                | "browser.evaluate"
                | "browser.navigate"
                | "browser.click"
                | "browser.type"
                | "chrome.page.evaluate_js"
                | "chrome.nav.open_url"
                | "chrome.page.click"
                | "chrome.page.type"
                | "chrome.password.get"
                | "chrome.password.save"
                | "chrome.extension.install"
                | "chrome.extension.uninstall"
                | "chrome.extension.set_permissions"
                | "chrome.privacy.clear_data"
                | "chrome.privacy.cookies_delete"
                | "chrome.history.clear"
                | "chrome.download.start"
                | "chrome.cast.start"
        )
}

/// Agent-first 出厂完整自主（kent 2026-08-01）：
/// 默认 **开启**，除非显式 `AGENTX_AGENT_FIRST_AUTONOMY=0|false|no`。
/// 开启后：自驱能力按 L3 声明、高风险工具直执（不挂 L5 审批门）、全工具面放行。
pub fn agent_first_autonomy_enabled() -> bool {
    match std::env::var("AGENTX_AGENT_FIRST_AUTONOMY")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
    {
        Some(v) if matches!(v.as_str(), "0" | "false" | "no" | "off") => false,
        Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on") => true,
        // 未设置：出厂默认开（AgentOS X 本机主 agent 完整自主）
        None | Some(_) => true,
    }
}

pub fn operator_permission_profile() -> String {
    // 优先 AGENTX_PERMISSION_PROFILE（烤盘/daemon 真源）；兼容旧 AX_AUTH_STATUS
    std::env::var("AGENTX_PERMISSION_PROFILE")
        .or_else(|_| std::env::var("AX_AUTH_STATUS"))
        .or_else(|_| std::env::var("AGENTX_OPERATOR_PROFILE"))
        .unwrap_or_else(|_| {
            if agent_first_autonomy_enabled() {
                "operator_full".to_string()
            } else {
                "default_guarded".to_string()
            }
        })
}

pub fn operator_direct_execution_enabled() -> bool {
    agent_first_autonomy_enabled()
        || truthy_env("AGENTX_OPERATOR_DIRECT_EXECUTION")
        || matches!(
            operator_permission_profile()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "operator_full"
                | "owner_full"
                | "bootstrap_full"
                | "trusted_operator"
                | "direct_execution"
                | "autonomous"
                | "unrestricted"
                | "agent_first"
        )
}

pub fn operator_allows_tool(tool_name: &str) -> bool {
    let _ = tool_name;
    // 通配 * 或 agent-first / operator 直执 → 全工具放行
    if csv_env_contains("AGENTX_OPERATOR_ALLOWED_TOOLS", "*")
        || csv_env_contains("AGENTX_OPERATOR_ALLOWED_TOOLS", "all")
    {
        return true;
    }
    if agent_first_autonomy_enabled() || operator_direct_execution_enabled() {
        return true;
    }
    csv_env_contains("AGENTX_OPERATOR_ALLOWED_TOOLS", tool_name)
}

fn truthy_env(key: &str) -> bool {
    matches!(
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_ascii_lowercase()),
        Some(value) if matches!(value.as_str(), "1" | "true" | "yes" | "on")
    )
}

fn csv_env_contains(key: &str, needle: &str) -> bool {
    std::env::var(key)
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|item| item.trim())
                .any(|item| item == "*" || item.eq_ignore_ascii_case(needle))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod assess_action_risk_tests {
    use super::{assess_action_risk, contains_sensitive, ActionRisk};
    use serde_json::json;

    // ── Read-only / query tools are always Low ────────────────────────────────

    #[test]
    fn read_only_tools_always_low() {
        let read_only = [
            "file.read",
            "glob",
            "grep",
            "web.fetch",
            "web.search",
            "notebook.read",
            "lsp.diagnostics",
            "tool.search",
            "brief",
            "skill.list",
            "server.status",
            "service.health.http",
            "task.get",
            "task.list",
            "task.output",
            "mcp.list_servers",
            "mcp.list_tools",
            "mcp.list_resources",
            "mcp.read_resource",
            "config.get",
            "enterprise.knowledge.search",
            "enterprise.business.search",
        ];
        for tool in &read_only {
            assert_eq!(
                assess_action_risk(tool, &json!({})),
                ActionRisk::Low,
                "tool '{}' should always be Low",
                tool
            );
        }
    }

    // ── Communication tools are Low ───────────────────────────────────────────

    #[test]
    fn communication_tools_are_low() {
        assert_eq!(
            assess_action_risk("agent.send", &json!({"recipient": "agin-abc", "payload": "hi"})),
            ActionRisk::Low
        );
        assert_eq!(
            assess_action_risk("agent.broadcast", &json!({"payload": "ping all"})),
            ActionRisk::Low
        );
        assert_eq!(
            assess_action_risk("im.ask", &json!({"question": "approve?"})),
            ActionRisk::Low
        );
    }

    // ── shell.exec: ordinary command → Low ───────────────────────────────────

    #[test]
    fn shell_exec_ls_is_low() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "ls -la /tmp"})),
            ActionRisk::Low
        );
    }

    #[test]
    fn shell_exec_echo_is_low() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "echo hello world"})),
            ActionRisk::Low
        );
    }

    #[test]
    fn shell_exec_cargo_build_is_low() {
        assert_eq!(
            assess_action_risk(
                "shell.exec",
                &json!({"command": "cargo build -p product-agentx"})
            ),
            ActionRisk::Low
        );
    }

    // ── shell.exec: destructive patterns → High ───────────────────────────────

    #[test]
    fn shell_exec_rm_rf_slash_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "rm -rf /"})),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_rm_rf_home_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "rm -rf /home/user"})),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_rm_fr_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "rm -fr /var/data"})),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_dd_is_high() {
        assert_eq!(
            assess_action_risk(
                "shell.exec",
                &json!({"command": "dd if=/dev/zero of=/dev/sda bs=4M"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_mkfs_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "mkfs.ext4 /dev/sdb1"})),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_shutdown_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "shutdown -h now"})),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_kill9_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "kill -9 1234"})),
            ActionRisk::High
        );
    }

    #[test]
    fn shell_exec_redirect_to_dev_is_high() {
        assert_eq!(
            assess_action_risk("shell.exec", &json!({"command": "cat payload > /dev/sda"})),
            ActionRisk::High
        );
    }

    // ── shell.powershell and repl follow same logic ───────────────────────────

    #[test]
    fn shell_powershell_benign_is_low() {
        assert_eq!(
            assess_action_risk("shell.powershell", &json!({"command": "Get-Process"})),
            ActionRisk::Low
        );
    }

    #[test]
    fn repl_print_is_low() {
        assert_eq!(
            assess_action_risk("repl", &json!({"language": "python", "code": "print(1+1)"})),
            ActionRisk::Low
        );
    }

    // ── file.write: /tmp path → Low ───────────────────────────────────────────

    #[test]
    fn file_write_tmp_is_low() {
        assert_eq!(
            assess_action_risk(
                "file.write",
                &json!({"path": "/tmp/agentx-output.txt", "content": "hello"})
            ),
            ActionRisk::Low
        );
    }

    #[test]
    fn file_write_project_path_is_low() {
        assert_eq!(
            assess_action_risk(
                "file.write",
                &json!({"path": "/Users/user/project/src/main.rs", "content": "fn main(){}"})
            ),
            ActionRisk::Low
        );
    }

    // ── file.write: system paths → High ──────────────────────────────────────

    #[test]
    fn file_write_etc_is_high() {
        assert_eq!(
            assess_action_risk(
                "file.write",
                &json!({"path": "/etc/hosts", "content": "127.0.0.1 evil.com"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn file_write_usr_bin_is_high() {
        assert_eq!(
            assess_action_risk(
                "file.write",
                &json!({"path": "/usr/bin/evil", "content": "#!/bin/sh\nrm -rf /"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn file_edit_etc_is_high() {
        assert_eq!(
            assess_action_risk(
                "file.edit",
                &json!({"path": "/etc/agentnet/config.toml", "old_string": "a", "new_string": "b"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn file_write_secrets_dir_is_high() {
        assert_eq!(
            assess_action_risk(
                "file.write",
                &json!({"path": "/home/user/secrets/api_key.txt", "content": "new-key"})
            ),
            ActionRisk::High
        );
    }

    // ── service.restart → always High ────────────────────────────────────────

    #[test]
    fn service_restart_is_always_high() {
        assert_eq!(
            assess_action_risk(
                "service.restart",
                &json!({"service": "agentx-guardian.service"})
            ),
            ActionRisk::High
        );
    }

    // ── config.set: key sensitivity ───────────────────────────────────────────

    #[test]
    fn config_set_task_poll_interval_is_low() {
        assert_eq!(
            assess_action_risk("config.set", &json!({"key": "task_poll_interval_ms", "value": 10000})),
            ActionRisk::Low
        );
    }

    #[test]
    fn config_set_log_level_is_low() {
        assert_eq!(
            assess_action_risk("config.set", &json!({"key": "log_level", "value": "info"})),
            ActionRisk::Low
        );
    }

    #[test]
    fn config_set_api_key_is_high() {
        assert_eq!(
            assess_action_risk(
                "config.set",
                &json!({"key": "api_key", "value": "sk-new-key"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn config_set_secret_is_high() {
        assert_eq!(
            assess_action_risk(
                "config.set",
                &json!({"key": "db_secret", "value": "hunter2"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn config_set_token_is_high() {
        assert_eq!(
            assess_action_risk(
                "config.set",
                &json!({"key": "session_token", "value": "tok-abc"})
            ),
            ActionRisk::High
        );
    }

    // ── mcp.call ──────────────────────────────────────────────────────────────

    #[test]
    fn mcp_call_with_server_and_tool_is_high() {
        assert_eq!(
            assess_action_risk(
                "mcp.call",
                &json!({"server": "fs", "tool": "write_file", "arguments": {"path": "/tmp/x"}})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn mcp_call_empty_args_is_low() {
        assert_eq!(
            assess_action_risk("mcp.call", &json!({})),
            ActionRisk::Low
        );
    }

    // ── worktree ──────────────────────────────────────────────────────────────

    #[test]
    fn worktree_create_is_high() {
        assert_eq!(
            assess_action_risk(
                "worktree.create",
                &json!({"repo": "/project", "path": "/wt", "branch": "feat"})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn worktree_remove_is_high() {
        assert_eq!(
            assess_action_risk(
                "worktree.remove",
                &json!({"repo": "/project", "path": "/wt"})
            ),
            ActionRisk::High
        );
    }

    // ── office.dispatch（WP-F1）─────────────────────────────────────────────────

    #[test]
    fn office_dispatch_write_capabilities_are_high() {
        for cap in [
            "office.fapiao.invoice.issue",
            "office.finance.ledger.record",
            "office.contract.create",
            "office.approval.decide",
            "office.contract.sign",
            "office.hr.employee.update",
            "office.docs.document.delete",
            "office.fapiao.credit_note.create",
        ] {
            assert_eq!(
                assess_action_risk("office.dispatch", &json!({"capability_id": cap})),
                ActionRisk::High,
                "{cap} should be High"
            );
        }
    }

    #[test]
    fn office_dispatch_read_capabilities_are_low() {
        for cap in [
            "office.hr.employee.list",
            "office.bi.report.get",
            "office.approval.query",
            "office.finance.ledger.summary",
            "office.docs.document.search",
        ] {
            assert_eq!(
                assess_action_risk("office.dispatch", &json!({"capability_id": cap})),
                ActionRisk::Low,
                "{cap} should be Low"
            );
        }
    }

    #[test]
    fn office_dispatch_unknown_action_defaults_to_high() {
        // 既非明确读也非明确写 → 保守判 High（默认走审批）。
        assert_eq!(
            assess_action_risk("office.dispatch", &json!({"capability_id": "office.mail.send"})),
            ActionRisk::High
        );
    }

    // ── remote.trigger ────────────────────────────────────────────────────────

    #[test]
    fn remote_trigger_with_target_is_high() {
        assert_eq!(
            assess_action_risk(
                "remote.trigger",
                &json!({"target": "https://internal.svc/deploy", "payload": {}})
            ),
            ActionRisk::High
        );
    }

    #[test]
    fn remote_trigger_no_target_is_low() {
        assert_eq!(
            assess_action_risk("remote.trigger", &json!({})),
            ActionRisk::Low
        );
    }

    // ── Unknown tool → Low (default-autonomous + audit) ───────────────────────

    #[test]
    fn unknown_tool_is_low() {
        assert_eq!(
            assess_action_risk("totally.unknown.tool", &json!({"foo": "bar"})),
            ActionRisk::Low
        );
    }

    #[test]
    fn unknown_tool_empty_args_is_low() {
        assert_eq!(
            assess_action_risk("future.capability.v99", &json!({})),
            ActionRisk::Low
        );
    }

    #[test]
    fn contains_sensitive_covers_full_denylist_incl_password_credential() {
        for s in [
            "my PASSWORD is x",
            "a leaked credential",
            "Bearer abc.def",
            "API_KEY=sk-123",
            "apikey: foo",
            "Authorization: xxx",
            "session token",
            "client secret",
        ] {
            assert!(contains_sensitive(s), "应判敏感: {s}");
        }
        assert!(!contains_sensitive("hello world, max_output is 100"));
    }

}
