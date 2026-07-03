//! A-3 ForgeScheduler：Forge 主动调度器（缺口 2 闭合·调度层）。
//!
//! 把 Forge 从「被动任务板」升级为「主动调度器」：daemon 主循环每拍调 [`ForgeScheduler::tick`]，
//! 拉本机 inbox → 按任务职能路由 → 派给本机/跨机职能 agent → 回写 Discuss 评论留 evidence。
//!
//! ## 调度流程（每 tick）
//!
//! 1. `ForgeV2Client::inbox_list_for(daemon_actor)` 拉本 daemon 的 inbox；
//! 2. 过滤 `state == "unread"`（forge-api 未读）且 `task.id not in dispatched`（本调度器已处理·防重复派单）；
//! 3. 对每条 inbox item：
//!    - 从 `task.name` 或 `task.body` header `开发角色=后端工程师` 解析职能
//!      （先试 `AgentFunction::from_str_ci(task.name)`·未命中再扫 body header）；
//!    - `FleetRoster::dispatch_to_function(function, daemon_actor, payload)` 派单：
//!      - `DispatchTarget::Local(agent_id)` → 回写 `开发角色=<职能> agent_id=<daemon_actor> 已派单给 <agent_id>`；
//!      - `DispatchTarget::Remote { peer_id, .. }` → 回写 `已跨机派给 peer=<peer_id>`；
//!      - `DispatchTarget::Spooled { peer_id }` → 回写 `peer=<peer_id> 离线·已落 spool`；
//!      - `DispatchTarget::None` → 回写 `无可用职能 agent·待 spawn` + **不**标 dispatched（下 tick 可重试）；
//!    - 回写用 `TaskCommand::discuss`·SeqConflict（HTTP 409）时用 `latest_task.seq` 重试一次。
//!
//! ## 与主循环的对接
//!
//! A-4 在 `runtime.rs::run_daemon_loop` 紧跟 `tick_functional_roster_reasoning` 后调 `scheduler.tick().await`；
//! forge-api 未起（health 失败）时 scheduler 返回空报告·不阻塞主循环。
//!
//! ## 不做
//!
//! - 不做 cron/优先级调度（按 inbox 顺序处理·先进先出）；
//! - 不做任务拆分（整条 task 派给一个职能 agent·复杂拆分由 agent LLM 自驱）；
//! - 不做重试退避（SeqConflict 只重试一次·连续失败留 evidence 由人工/自驱循环处理）。

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::agent_function::AgentFunction;
use crate::fleet_roster::{DispatchTarget, FleetRoster};
use crate::forge_v2_client::{ForgeV2Client, ForgeV2Error, TaskCommand, V2InboxItem, V2Task};

/// ForgeScheduler 每 tick 的报告（落 evidence + 日志用）。
#[derive(Debug, Clone, Default)]
pub struct SchedulerTickReport {
    /// 拉到的 inbox 条目数。
    pub inbox_pulled: usize,
    /// 成功派单（Local/Remote/Spooled 都算）的条目数。
    pub dispatched: usize,
    /// 回写 Discuss 评论成功的条目数。
    pub writebacks: usize,
    /// SeqConflict 重试次数（每条最多重试一次·计 1）。
    pub conflicts: usize,
    /// 因 `DispatchTarget::None` 未派单的条目数（下 tick 可重试）。
    pub no_agent_available: usize,
    /// 跳过（已 dispatched 或非 unread）的条目数。
    pub skipped: usize,
    /// 网络错误次数（inbox 拉取/回写失败的累计）。
    pub errors: usize,
}

impl SchedulerTickReport {
    pub fn is_empty(&self) -> bool {
        self.inbox_pulled == 0
            && self.dispatched == 0
            && self.writebacks == 0
            && self.conflicts == 0
            && self.no_agent_available == 0
            && self.skipped == 0
            && self.errors == 0
    }
}

/// Forge 主动调度器。
///
/// 持有 `Arc<ForgeV2Client>`（HTTP 客户端）+ `Arc<FleetRoster>`（路由底座）+ `dispatched` 去重表。
/// 线程安全：`dispatched` 用 `Mutex<HashSet<String>>`·client 和 roster 本身线程安全。
pub struct ForgeScheduler {
    client: Arc<ForgeV2Client>,
    roster: Arc<FleetRoster>,
    /// 已派单的 task_id 集合（防同一任务多 tick 重复派单）。
    /// 注：`DispatchTarget::None` 不入此集合（下 tick 可重试）。
    dispatched: Mutex<HashSet<String>>,
    /// 本 daemon 的 actor 名（inbox 过滤 + 回写 actor 字段用）。
    daemon_actor: String,
}

impl std::fmt::Debug for ForgeScheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeScheduler")
            .field("daemon_actor", &self.daemon_actor)
            .field(
                "dispatched_count",
                &self.dispatched.lock().map(|s| s.len()).unwrap_or(0),
            )
            .finish()
    }
}

impl ForgeScheduler {
    /// 构造调度器。`base_url` 形如 `http://127.0.0.1:18120`；`daemon_actor` = 本 daemon 的 principal_id。
    pub fn new(
        base_url: impl Into<String>,
        daemon_actor: impl Into<String>,
        roster: Arc<FleetRoster>,
    ) -> Self {
        let actor: String = daemon_actor.into();
        let client = Arc::new(ForgeV2Client::new(base_url, actor.clone()));
        Self {
            client,
            roster,
            dispatched: Mutex::new(HashSet::new()),
            daemon_actor: actor,
        }
    }

    /// 从已构造的 client + roster 建 scheduler（A-4 注入主循环用·复用 daemon 已有 client）。
    pub fn with_client(client: Arc<ForgeV2Client>, roster: Arc<FleetRoster>) -> Self {
        let actor = client.actor().to_string();
        Self {
            client,
            roster,
            dispatched: Mutex::new(HashSet::new()),
            daemon_actor: actor,
        }
    }

    /// 本 daemon 的 actor 名。
    pub fn daemon_actor(&self) -> &str {
        &self.daemon_actor
    }

    /// 已派单 task_id 数（监控/证据用）。
    pub fn dispatched_count(&self) -> usize {
        self.dispatched.lock().map(|s| s.len()).unwrap_or(0)
    }

    /// 重置已派单表（测试/重启用·生产不清空·防重派）。
    #[cfg(test)]
    pub fn reset_dispatched(&self) {
        if let Ok(mut s) = self.dispatched.lock() {
            s.clear();
        }
    }

    /// 主动调度一拍：拉 inbox → 路由职能 → 派单 → 回写 Discuss。
    ///
    /// forge-api 不可达时返回空报告（`errors` 计 1）·不 panic·不阻塞主循环。
    pub async fn tick(&self) -> SchedulerTickReport {
        let mut report = SchedulerTickReport::default();

        // 1. 拉本 daemon 的 inbox
        let inbox: Vec<V2InboxItem> = match self.client.inbox_list_for(&self.daemon_actor).await {
            Ok(items) => items,
            Err(_) => {
                report.errors = 1;
                return report;
            }
        };
        report.inbox_pulled = inbox.len();

        // 2. 逐条处理
        for item in inbox {
            // 只处理 unread（forge-api 的 inbox state 语义）·非 unread 跳过
            if item.state != "unread" {
                report.skipped += 1;
                continue;
            }
            // 已派单的 task 跳过（防重派）
            if self.is_dispatched(&item.task.id) {
                report.skipped += 1;
                continue;
            }

            // 3. 解析职能 + 派单 + 回写
            let function = parse_function_from_task(&item.task);
            let payload = build_dispatch_payload(&item.task, &function);
            let target = self
                .roster
                .dispatch_to_function(&function, &self.daemon_actor, &payload);

            match &target {
                DispatchTarget::Local(agent_id) => {
                    report.dispatched += 1;
                    let body = format!(
                        "开发角色={} agent_id={} 已派单给 {}",
                        function.display_zh(),
                        self.daemon_actor,
                        agent_id
                    );
                    self.writeback_with_retry(&item.task, &body, &mut report).await;
                    self.mark_dispatched(&item.task.id);
                }
                DispatchTarget::Remote { peer_id, .. } => {
                    report.dispatched += 1;
                    let body = format!(
                        "开发角色={} agent_id={} 已跨机派给 peer={}",
                        function.display_zh(),
                        self.daemon_actor,
                        peer_id
                    );
                    self.writeback_with_retry(&item.task, &body, &mut report).await;
                    self.mark_dispatched(&item.task.id);
                }
                DispatchTarget::Spooled { peer_id } => {
                    report.dispatched += 1;
                    let body = format!(
                        "开发角色={} agent_id={} peer={} 离线·已落 spool 待重连推送",
                        function.display_zh(),
                        self.daemon_actor,
                        peer_id
                    );
                    self.writeback_with_retry(&item.task, &body, &mut report).await;
                    self.mark_dispatched(&item.task.id);
                }
                DispatchTarget::None => {
                    report.no_agent_available += 1;
                    let body = format!(
                        "开发角色={} agent_id={} 无可用职能 agent·待 spawn 后下拍重试",
                        function.display_zh(),
                        self.daemon_actor
                    );
                    // None 也回写（告知人类/上游·不标 dispatched·下 tick 可重试）
                    self.writeback_with_retry(&item.task, &body, &mut report).await;
                    // 不入 dispatched 集合
                }
            }
        }

        report
    }

    /// 回写 Discuss 评论·SeqConflict 时用 latest_task.seq 重试一次。
    async fn writeback_with_retry(
        &self,
        task: &V2Task,
        body: &str,
        report: &mut SchedulerTickReport,
    ) {
        let cmd = TaskCommand::discuss(&self.daemon_actor, &task.id, task.seq, body);
        match self.client.task_command(cmd).await {
            Ok(_) => {
                report.writebacks += 1;
            }
            Err(ForgeV2Error::SeqConflict { latest_task, .. }) => {
                report.conflicts += 1;
                // 用最新 seq 重试一次
                let retry_cmd =
                    TaskCommand::discuss(&self.daemon_actor, &latest_task.id, latest_task.seq, body);
                match self.client.task_command(retry_cmd).await {
                    Ok(_) => {
                        report.writebacks += 1;
                    }
                    Err(_) => {
                        report.errors += 1;
                    }
                }
            }
            Err(_) => {
                report.errors += 1;
            }
        }
    }

    fn is_dispatched(&self, task_id: &str) -> bool {
        self.dispatched
            .lock()
            .map(|s| s.contains(task_id))
            .unwrap_or(false)
    }

    fn mark_dispatched(&self, task_id: &str) {
        if let Ok(mut s) = self.dispatched.lock() {
            s.insert(task_id.to_string());
        }
    }
}

/// 从 task 解析职能：先试 `task.name`（from_str_ci）·未命中再扫 `task.body` 的 `开发角色=xxx` header。
///
/// `from_str_ci` 对未知非空值落 `Custom`·故先检 task.name 是否为已知内建职能码/中文名；
/// 都不命中落 `General`（兜底派给通用助理）。
fn parse_function_from_task(task: &V2Task) -> AgentFunction {
    // 1. 先试 task.name（很多任务 name = 职能码或中文·如 "财务-对账" / "finance" / "客服工单#123"）
    //    from_str_ci 对含职能关键词的 name 会命中（如 "财务-对账" trim 后 lower = "财务-对账" 不直接命中
    //    "财务"·故先扫 name 是否以已知职能词开头或包含）。
    if let Some(f) = scan_function_in_text(&task.name) {
        return f;
    }
    // 2. 扫 body 的 `开发角色=xxx` header（daemon 间约定的结构化字段）
    if let Some(f) = scan_role_header(&task.body) {
        return f;
    }
    // 3. 兜底 General
    AgentFunction::General
}

/// 在文本中扫描已知职能关键词（中文名 + 英文码 + 别名）·命中返该职能。
/// 扫描顺序：内建 6 职能（运营/财务/客服/营销/行政/招聘）·逐个查关键词是否出现。
fn scan_function_in_text(text: &str) -> Option<AgentFunction> {
    // 归一化：小写 + 把空白/连字符归一为下划线（"Customer Service" → "customer_service"）。
    // 这样关键词表只需下划线变体·中文名不受影响（中文无空格/连字符）。
    let lower = text.to_ascii_lowercase();
    let normalized: String = lower
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == '-' || c == '_' {
                '_'
            } else {
                c
            }
        })
        .collect();
    // 关键词表（与 AgentFunction::from_str_ci 对齐·但用 contains 而非 exact match）
    // 顺序重要：更具体的先判（如 "customer_service" 先于 "service"·但本表都是单职能·无冲突）
    let table: &[(&[&str], AgentFunction)] = &[
        (&["operations", "运营", "ops"], AgentFunction::Operations),
        (&["finance", "财务", "记账"], AgentFunction::Finance),
        (
            &["customer_service", "客服", "support"],
            AgentFunction::CustomerService,
        ),
        (&["marketing", "营销", "市场"], AgentFunction::Marketing),
        (&["administration", "admin_func", "行政"], AgentFunction::Administration),
        (&["recruiting", "recruitment", "招聘", "hr"], AgentFunction::Recruiting),
    ];
    for (keywords, func) in table {
        for kw in *keywords {
            if normalized.contains(kw) {
                return Some(func.clone());
            }
        }
    }
    None
}

/// 扫 body 的 `开发角色=xxx` 行（AGENTS.md 交接身份强制规则的 header 格式）。
fn scan_role_header(body: &str) -> Option<AgentFunction> {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("开发角色") {
            // 去掉可能的 `=` 或 `：` 或 `:` 分隔
            let rest = rest
                .strip_prefix('=')
                .or_else(|| rest.strip_prefix('：'))
                .or_else(|| rest.strip_prefix(':'))
                .unwrap_or(rest)
                .trim();
            if rest.is_empty() {
                continue;
            }
            // rest 可能是 "后端工程师" / "客服" / "finance" 等·from_str_ci 会落 Custom 或命中内建
            let func = AgentFunction::from_str_ci(rest);
            // 命中 General（默认值）不算·只有真命中内建或 Custom(非空) 才算
            if !matches!(func, AgentFunction::General) {
                return Some(func);
            }
        }
    }
    None
}

/// 构造派给职能 agent 的 payload（喂 agent LLM 的任务上下文）。
fn build_dispatch_payload(task: &V2Task, function: &AgentFunction) -> String {
    format!(
        "[ForgeScheduler 派单] task_id={} seq={} 职能={}\nname: {}\nbody:\n{}",
        task.id,
        task.seq,
        function.display_zh(),
        task.name,
        task.body
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_function::AgentFunction;
    use crate::fleet_roster::FleetRoster;
    use crate::functional_agent::{FunctionalAgentRoster, FunctionalAgentSpec};
    use crate::persona::AgentPersona;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn persona(name: &str) -> AgentPersona {
        let mut p = AgentPersona::default();
        p.name = name.to_string();
        p
    }

    /// 构造一个含 finance agent 的 FleetRoster（local）。
    fn roster_with_finance() -> FleetRoster {
        let mut local = FunctionalAgentRoster::new();
        local.spawn(AgentFunction::Finance, persona("财务A"));
        FleetRoster::new(local)
    }

    /// 构造一个空 FleetRoster（无任何 agent·触发 DispatchTarget::None）。
    fn empty_roster() -> FleetRoster {
        FleetRoster::new(FunctionalAgentRoster::new())
    }

    /// 构造一个 inbox item JSON（模拟 forge-api /api/v2/inbox 响应的 items[] 一项）。
    fn inbox_item(task_id: &str, seq: u64, name: &str, body: &str) -> serde_json::Value {
        serde_json::json!({
            "id": format!("inbox-{}", task_id),
            "task": {
                "id": task_id,
                "seq": seq,
                "name": name,
                "body": body,
                "status": "open",
                "product": "agentos-x",
                "layer": "product",
                "platform": "linux",
                "version": "1.0.0",
                "description": "",
                "attachments": []
            },
            "reason": "new_task",
            "state": "unread",
            "sender_actor": "user",
            "recipient_actor": "daemon-1"
        })
    }

    fn inbox_response(items: &[serde_json::Value]) -> serde_json::Value {
        serde_json::json!({ "items": items })
    }

    fn task_command_response(task_id: &str, seq: u64) -> serde_json::Value {
        serde_json::json!({
            "task": {
                "id": task_id,
                "seq": seq,
                "name": "",
                "body": "",
                "status": "open",
                "product": "agentos-x",
                "layer": "product",
                "platform": "linux",
                "version": "1.0.0",
                "description": "",
                "attachments": []
            },
            "event": {
                "event_seq": 1,
                "task_seq": seq,
                "event_id": "evt-1",
                "command_id": "cmd-1",
                "event_type": "discuss",
                "actor": "daemon-1",
                "task": {
                    "id": task_id,
                    "seq": seq,
                    "name": "",
                    "body": "",
                    "status": "open",
                    "product": "agentos-x",
                    "layer": "product",
                    "platform": "linux",
                    "version": "1.0.0",
                    "description": "",
                    "attachments": []
                },
                "needs_human_review": false,
                "created_at": "2026-07-02T00:00:00Z"
            }
        })
    }

    #[tokio::test]
    async fn tick_dispatches_to_matching_function_agent() {
        let server = MockServer::start().await;
        // inbox 返回一条 finance 任务
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(inbox_response(&[
                inbox_item("TASK-1", 0, "财务对账", "请核对本月账目"),
            ])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        // task_command（discuss 回写）成功
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(task_command_response("TASK-1", 1)))
            .mount(&server)
            .await;

        let roster = Arc::new(roster_with_finance());
        let sched = ForgeScheduler::new(server.uri(), "daemon-1", roster);
        let report = sched.tick().await;

        assert_eq!(report.inbox_pulled, 1);
        assert_eq!(report.dispatched, 1);
        assert_eq!(report.writebacks, 1);
        assert_eq!(report.conflicts, 0);
        assert_eq!(report.no_agent_available, 0);
        assert_eq!(sched.dispatched_count(), 1);
    }

    #[tokio::test]
    async fn tick_skips_already_dispatched_task() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(inbox_response(&[
                inbox_item("TASK-2", 0, "财务对账", "请核对"),
            ])))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(task_command_response("TASK-2", 1)))
            .mount(&server)
            .await;

        let roster = Arc::new(roster_with_finance());
        let sched = ForgeScheduler::new(server.uri(), "daemon-1", roster);
        // 第一次 tick：派单
        let r1 = sched.tick().await;
        assert_eq!(r1.dispatched, 1);
        assert_eq!(sched.dispatched_count(), 1);
        // 第二次 tick：同一 task 应被跳过（已 dispatched）
        let r2 = sched.tick().await;
        assert_eq!(r2.inbox_pulled, 1);
        assert_eq!(r2.dispatched, 0);
        assert_eq!(r2.skipped, 1);
        assert_eq!(r2.writebacks, 0);
    }

    #[tokio::test]
    async fn tick_writes_back_no_available_agent() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(inbox_response(&[
                inbox_item("TASK-3", 0, "财务对账", "请核对"),
            ])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(task_command_response("TASK-3", 1)))
            .mount(&server)
            .await;

        // 空 roster：无 finance agent → DispatchTarget::None
        let roster = Arc::new(empty_roster());
        let sched = ForgeScheduler::new(server.uri(), "daemon-1", roster);
        let report = sched.tick().await;

        assert_eq!(report.inbox_pulled, 1);
        assert_eq!(report.dispatched, 0);
        assert_eq!(report.no_agent_available, 1);
        assert_eq!(report.writebacks, 1); // None 也回写
        // None 不入 dispatched
        assert_eq!(sched.dispatched_count(), 0);
    }

    #[tokio::test]
    async fn tick_retries_on_seq_conflict() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(inbox_response(&[
                inbox_item("TASK-4", 0, "财务对账", "请核对"),
            ])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        // 第一次 POST：409 SeqConflict + latest_task（seq=5）
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
                "status": "conflict",
                "error": "seq mismatch",
                "latest_task": {
                    "id": "TASK-4",
                    "seq": 5,
                    "name": "财务对账",
                    "body": "请核对",
                    "status": "open",
                    "product": "agentos-x",
                    "layer": "product",
                    "platform": "linux",
                    "version": "1.0.0",
                    "description": "",
                    "attachments": []
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        // 第二次 POST（重试）：200
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(task_command_response("TASK-4", 6)))
            .mount(&server)
            .await;

        let roster = Arc::new(roster_with_finance());
        let sched = ForgeScheduler::new(server.uri(), "daemon-1", roster);
        let report = sched.tick().await;

        assert_eq!(report.dispatched, 1);
        assert_eq!(report.conflicts, 1);
        assert_eq!(report.writebacks, 1); // 重试成功
        assert_eq!(report.errors, 0);
    }

    #[tokio::test]
    async fn tick_parses_function_from_task_body_header() {
        let server = MockServer::start().await;
        // name 不含职能词·body 含 `开发角色=客服` header
        Mock::given(method("GET"))
            .and(path("/api/v2/inbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(inbox_response(&[
                inbox_item(
                    "TASK-5",
                    0,
                    "工单 #12345",
                    "开发角色=客服\n用户咨询退款流程",
                ),
            ])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v2/tasks/commands"))
            .respond_with(ResponseTemplate::new(200).set_body_json(task_command_response("TASK-5", 1)))
            .mount(&server)
            .await;

        // roster 含客服 agent
        let mut local = FunctionalAgentRoster::new();
        local.spawn(AgentFunction::CustomerService, persona("客服A"));
        let roster = Arc::new(FleetRoster::new(local));
        let sched = ForgeScheduler::new(server.uri(), "daemon-1", roster);
        let report = sched.tick().await;

        // 应解析出 CustomerService 并派给客服 agent
        assert_eq!(report.dispatched, 1);
        assert_eq!(report.no_agent_available, 0);
    }

    #[tokio::test]
    async fn tick_returns_empty_report_when_forge_unreachable() {
        // 用一个不存在的端口模拟 forge-api 不可达
        let roster = Arc::new(roster_with_finance());
        let sched = ForgeScheduler::new(
            "http://127.0.0.1:1", // 不可达端口
            "daemon-1",
            roster,
        );
        let report = sched.tick().await;
        assert_eq!(report.inbox_pulled, 0);
        assert_eq!(report.errors, 1);
        assert!(report.is_empty() == false); // errors=1 → not empty
    }

    #[test]
    fn parse_function_from_name_finance() {
        let task = V2Task {
            id: "T".into(),
            seq: 0,
            name: "财务-月结对账".into(),
            body: "".into(),
            status: "open".into(),
            recipient_actor: None,
            commit: None,
            content: None,
            attachments: vec![],
            external_refs: vec![],
            product: "p".into(),
            layer: "l".into(),
            platform: "pl".into(),
            version: "v".into(),
            description: "".into(),
        };
        assert_eq!(
            parse_function_from_task(&task),
            AgentFunction::Finance
        );
    }

    #[test]
    fn parse_function_from_body_header_customer_service() {
        let task = V2Task {
            id: "T".into(),
            seq: 0,
            name: "工单 #999".into(),
            body: "开发角色=客服\n用户问题".into(),
            status: "open".into(),
            recipient_actor: None,
            commit: None,
            content: None,
            attachments: vec![],
            external_refs: vec![],
            product: "p".into(),
            layer: "l".into(),
            platform: "pl".into(),
            version: "v".into(),
            description: "".into(),
        };
        assert_eq!(
            parse_function_from_task(&task),
            AgentFunction::CustomerService
        );
    }

    #[test]
    fn parse_function_fallback_general() {
        let task = V2Task {
            id: "T".into(),
            seq: 0,
            name: "杂事".into(),
            body: "无 header".into(),
            status: "open".into(),
            recipient_actor: None,
            commit: None,
            content: None,
            attachments: vec![],
            external_refs: vec![],
            product: "p".into(),
            layer: "l".into(),
            platform: "pl".into(),
            version: "v".into(),
            description: "".into(),
        };
        assert_eq!(
            parse_function_from_task(&task),
            AgentFunction::General
        );
    }

    #[test]
    fn parse_function_from_english_code() {
        let task = V2Task {
            id: "T".into(),
            seq: 0,
            name: "finance: monthly close".into(),
            body: "".into(),
            status: "open".into(),
            recipient_actor: None,
            commit: None,
            content: None,
            attachments: vec![],
            external_refs: vec![],
            product: "p".into(),
            layer: "l".into(),
            platform: "pl".into(),
            version: "v".into(),
            description: "".into(),
        };
        assert_eq!(
            parse_function_from_task(&task),
            AgentFunction::Finance
        );
    }

    #[test]
    fn parse_function_recruiting_from_body() {
        let task = V2Task {
            id: "T".into(),
            seq: 0,
            name: "任务".into(),
            body: "开发角色=招聘\n筛简历".into(),
            status: "open".into(),
            recipient_actor: None,
            commit: None,
            content: None,
            attachments: vec![],
            external_refs: vec![],
            product: "p".into(),
            layer: "l".into(),
            platform: "pl".into(),
            version: "v".into(),
            description: "".into(),
        };
        assert_eq!(
            parse_function_from_task(&task),
            AgentFunction::Recruiting
        );
    }

    #[test]
    fn config_drives_roster_build_with_finance() {
        // 验证 spawn_from_specs 与 scheduler 兼容
        let json = r#"[{"function": "finance", "name": "财务A"}]"#;
        let specs = crate::functional_agent::parse_roster_config(json);
        let mut local = FunctionalAgentRoster::new();
        local.spawn_from_specs(&specs);
        let roster = FleetRoster::new(local);
        let _sched = ForgeScheduler::new("http://127.0.0.1:18120", "daemon-1", Arc::new(roster));
        // 构造不 panic 即可
    }

    #[test]
    fn scan_function_in_text_handles_mixed_case() {
        assert_eq!(
            scan_function_in_text("FINANCE report"),
            Some(AgentFunction::Finance)
        );
        assert_eq!(
            scan_function_in_text("Customer Service ticket"),
            Some(AgentFunction::CustomerService)
        );
        assert_eq!(scan_function_in_text("random text"), None);
    }

    #[test]
    fn scan_role_header_handles_separators() {
        assert_eq!(
            scan_role_header("开发角色=财务\n对账"),
            Some(AgentFunction::Finance)
        );
        assert_eq!(
            scan_role_header("开发角色：客服\n问题"),
            Some(AgentFunction::CustomerService)
        );
        assert_eq!(scan_role_header("无 header"), None);
        // General 关键词不算（from_str_ci 的 General 被显式排除）
        assert_eq!(scan_role_header("开发角色=通用"), None);
    }
}
