//! T6 人机入口接管：自然语言请求 → agent 推理/规划 → 机器操作分派。
//!
//! 设计原则：
//! - 纯编排策略，不内嵌 LLM 或执行引擎
//! - planner / dispatcher 上层注入，便于测试和替换
//! - dispatch 失败不中断，收入 errors 继续处理其余意图

use serde_json::Value;

/// 入站自然语言请求
#[derive(Debug, Clone)]
pub struct NlRequest {
    /// 原始自然语言文本
    pub text: String,
    /// 发起方身份（可选；供 planner/dispatcher 做访控参考）
    pub principal: Option<String>,
}

/// 规划阶段产出的单个操作意图
#[derive(Debug, Clone)]
pub struct PlannedOp {
    /// 意图名称（如 "read_file"、"list_processes"、"query_service"）
    pub intent: String,
    /// 意图参数（结构由上层 planner 和 dispatcher 约定）
    pub args: Value,
}

/// 处理一条 NlRequest 后的最终结果
#[derive(Debug, Clone)]
pub struct NlOutcome {
    /// 面向用户的自然语言回复（汇总执行情况）
    pub reply: String,
    /// 成功执行的操作结果列表
    pub executed: Vec<String>,
    /// 执行失败的错误信息列表（不中断其余操作）
    pub errors: Vec<String>,
}

/// NL → 意图规划接口（上层注入；测试用 stub）
pub trait NlPlanner: Send + Sync {
    /// 将自然语言文本规划为有序操作列表
    fn plan(&self, text: &str) -> Vec<PlannedOp>;
}

/// 意图 → 机器操作分派接口（上层注入；对接 tools/services/objects）
pub trait OperationDispatcher: Send + Sync {
    /// 执行单个意图，返回描述结果的字符串，或错误信息
    fn dispatch(&self, intent: &str, args: &Value) -> Result<String, String>;
}

/// 人机入口编排器：持 planner + dispatcher 引用，驱动完整 NL→操作→回复流程
pub struct NlEntry<'a> {
    planner: &'a dyn NlPlanner,
    dispatcher: &'a dyn OperationDispatcher,
}

impl<'a> NlEntry<'a> {
    /// 构造 NlEntry，注入 planner 和 dispatcher
    pub fn new(planner: &'a dyn NlPlanner, dispatcher: &'a dyn OperationDispatcher) -> Self {
        Self { planner, dispatcher }
    }

    /// 处理一条自然语言请求，返回 NlOutcome
    ///
    /// 流程：
    /// 1. planner.plan(text) 获取 PlannedOp 列表
    /// 2. 逐个调用 dispatcher.dispatch
    /// 3. 成功结果写入 executed，失败写入 errors（不中断后续操作）
    /// 4. 根据 executed/errors 汇总生成 reply
    pub fn handle(&self, req: NlRequest) -> NlOutcome {
        let ops = self.planner.plan(&req.text);

        if ops.is_empty() {
            return NlOutcome {
                reply: "没有识别到可执行的操作。".to_string(),
                executed: vec![],
                errors: vec![],
            };
        }

        let mut executed = Vec::new();
        let mut errors = Vec::new();

        for op in &ops {
            match self.dispatcher.dispatch(&op.intent, &op.args) {
                Ok(result) => executed.push(result),
                Err(err) => errors.push(format!("[{}] {}", op.intent, err)),
            }
        }

        let reply = build_reply(&executed, &errors);
        NlOutcome { reply, executed, errors }
    }
}

fn build_reply(executed: &[String], errors: &[String]) -> String {
    match (executed.len(), errors.len()) {
        (0, 0) => "没有识别到可执行的操作。".to_string(),
        (n, 0) => format!("已成功执行 {} 项操作。", n),
        (0, e) => format!("执行失败 {} 项，未完成任何操作。", e),
        (n, e) => format!("成功执行 {} 项操作，{} 项遇到错误。", n, e),
    }
}

// ─────────────────────────── 测试 ──────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    // ── Stub planner：返回预设意图列表 ──────────────────────────────────────

    struct StubPlanner {
        ops: Vec<PlannedOp>,
    }

    impl StubPlanner {
        fn single(intent: &str, args: Value) -> Self {
            Self { ops: vec![PlannedOp { intent: intent.to_string(), args }] }
        }

        fn multi(ops: Vec<(&str, Value)>) -> Self {
            Self {
                ops: ops
                    .into_iter()
                    .map(|(i, a)| PlannedOp { intent: i.to_string(), args: a })
                    .collect(),
            }
        }

        fn empty() -> Self {
            Self { ops: vec![] }
        }
    }

    impl NlPlanner for StubPlanner {
        fn plan(&self, _text: &str) -> Vec<PlannedOp> {
            self.ops.clone()
        }
    }

    // ── Stub dispatcher：记录调用；可注入失败意图集合 ───────────────────────

    struct StubDispatcher {
        calls: Mutex<Vec<(String, Value)>>,
        fail_intents: Vec<String>,
    }

    impl StubDispatcher {
        fn new() -> Self {
            Self { calls: Mutex::new(vec![]), fail_intents: vec![] }
        }

        fn with_failures(fail_intents: Vec<&str>) -> Self {
            Self {
                calls: Mutex::new(vec![]),
                fail_intents: fail_intents.iter().map(|s| s.to_string()).collect(),
            }
        }

        fn recorded_calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl OperationDispatcher for StubDispatcher {
        fn dispatch(&self, intent: &str, args: &Value) -> Result<String, String> {
            self.calls.lock().unwrap().push((intent.to_string(), args.clone()));
            if self.fail_intents.contains(&intent.to_string()) {
                Err(format!("模拟失败: {}", intent))
            } else {
                Ok(format!("已执行: {} args={}", intent, args))
            }
        }
    }

    // ── T1: 单意图成功 ─────────────────────────────────────────────────────
    #[test]
    fn nl_entry_single_intent_success() {
        let planner = StubPlanner::single("read_file", json!({"path": "/etc/hosts"}));
        let dispatcher = StubDispatcher::new();
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "读取 /etc/hosts".to_string(),
            principal: None,
        });

        assert_eq!(outcome.executed.len(), 1, "应有1条成功记录");
        assert!(outcome.errors.is_empty(), "不应有错误");
        assert!(outcome.reply.contains("1 项操作"), "reply 应汇报1项操作");

        let calls = dispatcher.recorded_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "read_file");
    }

    // ── T2: 多意图全部成功 ────────────────────────────────────────────────
    #[test]
    fn nl_entry_multi_intent_all_success() {
        let planner = StubPlanner::multi(vec![
            ("list_processes", json!({})),
            ("query_service", json!({"name": "nginx"})),
            ("read_file", json!({"path": "/var/log/nginx/error.log"})),
        ]);
        let dispatcher = StubDispatcher::new();
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "查 nginx 状态和日志".to_string(),
            principal: Some("user-001".to_string()),
        });

        assert_eq!(outcome.executed.len(), 3, "应有3条成功记录");
        assert!(outcome.errors.is_empty());
        assert!(outcome.reply.contains("3 项操作"));

        let calls = dispatcher.recorded_calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "list_processes");
        assert_eq!(calls[1].0, "query_service");
        assert_eq!(calls[2].0, "read_file");
    }

    // ── T3: 单意图 dispatch 失败 → 进 errors，不中断 ─────────────────────
    #[test]
    fn nl_entry_single_dispatch_failure_goes_to_errors() {
        let planner = StubPlanner::single("delete_file", json!({"path": "/important"}));
        let dispatcher = StubDispatcher::with_failures(vec!["delete_file"]);
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "删除重要文件".to_string(),
            principal: None,
        });

        assert!(outcome.executed.is_empty());
        assert_eq!(outcome.errors.len(), 1);
        assert!(outcome.errors[0].contains("delete_file"));
        assert!(outcome.reply.contains("失败"));
    }

    // ── T4: 多意图部分失败，其余继续执行 ──────────────────────────────────
    #[test]
    fn nl_entry_partial_failure_continues_remaining() {
        let planner = StubPlanner::multi(vec![
            ("read_file", json!({"path": "/etc/hosts"})),
            ("bad_op", json!({})),
            ("list_processes", json!({})),
        ]);
        let dispatcher = StubDispatcher::with_failures(vec!["bad_op"]);
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "混合操作".to_string(),
            principal: None,
        });

        assert_eq!(outcome.executed.len(), 2, "成功2项");
        assert_eq!(outcome.errors.len(), 1, "失败1项");
        assert!(outcome.reply.contains("2 项操作"));
        assert!(outcome.reply.contains("1 项"));

        // 三个 dispatch 都应被调用（失败不中断）
        assert_eq!(dispatcher.recorded_calls().len(), 3);
    }

    // ── T5: 空 plan → NlOutcome 带提示 reply，executed/errors 均空 ─────────
    #[test]
    fn nl_entry_empty_plan_returns_no_op_outcome() {
        let planner = StubPlanner::empty();
        let dispatcher = StubDispatcher::new();
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "什么都不说".to_string(),
            principal: None,
        });

        assert!(outcome.executed.is_empty());
        assert!(outcome.errors.is_empty());
        assert!(!outcome.reply.is_empty(), "reply 应有提示文字");
        assert_eq!(dispatcher.recorded_calls().len(), 0, "空 plan 不触发 dispatch");
    }

    // ── T6: principal 字段传递（planner/dispatcher 层可自行使用）────────────
    #[test]
    fn nl_entry_principal_field_accepted() {
        let planner = StubPlanner::single("get_status", json!({}));
        let dispatcher = StubDispatcher::new();
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "查状态".to_string(),
            principal: Some("agent-42".to_string()),
        });

        // 此层不断言 principal 如何被使用（由注入的 planner/dispatcher 决定），
        // 只确认携带 principal 的请求能正常处理
        assert_eq!(outcome.executed.len(), 1);
        assert!(outcome.errors.is_empty());
    }

    // ── T7: 全部失败 → reply 体现全部失败 ────────────────────────────────
    #[test]
    fn nl_entry_all_fail_reply_reflects_all_errors() {
        let planner = StubPlanner::multi(vec![
            ("op_a", json!({})),
            ("op_b", json!({})),
        ]);
        let dispatcher = StubDispatcher::with_failures(vec!["op_a", "op_b"]);
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "全部都要失败".to_string(),
            principal: None,
        });

        assert!(outcome.executed.is_empty());
        assert_eq!(outcome.errors.len(), 2);
        assert!(outcome.reply.contains("失败"));
    }

    // ── T8: 大量意图，顺序保证 ────────────────────────────────────────────
    #[test]
    fn nl_entry_large_plan_preserves_order() {
        let ops: Vec<(&str, Value)> = (0..20)
            .map(|i| {
                let intent = Box::leak(format!("op_{:02}", i).into_boxed_str()) as &str;
                (intent, json!({"index": i}))
            })
            .collect();

        let planner = StubPlanner::multi(ops);
        let dispatcher = StubDispatcher::new();
        let entry = NlEntry::new(&planner, &dispatcher);

        let outcome = entry.handle(NlRequest {
            text: "批量操作".to_string(),
            principal: None,
        });

        assert_eq!(outcome.executed.len(), 20);
        assert!(outcome.errors.is_empty());

        let calls = dispatcher.recorded_calls();
        assert_eq!(calls.len(), 20);
        // 验证顺序
        for (i, (intent, args)) in calls.iter().enumerate() {
            assert_eq!(*intent, format!("op_{:02}", i));
            assert_eq!(args["index"], i as i64);
        }
    }
}
