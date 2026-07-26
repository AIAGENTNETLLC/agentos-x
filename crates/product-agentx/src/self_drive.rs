//! V3.2 Agent 自主驱动回路基座（WP1，纯加法，未接 `runtime.rs::run_daemon_loop`）。
//!
//! 对应 `docs/platform/protocol/Bridge_Protocol_V3.2.md` 的 `REASONING ↔ WAITING`
//! 主动循环与 `ReasonTrigger` / `SelfDrivingTrigger` 体系。本模块只做**纯逻辑**：
//! Trigger 类型、条件求值器、REASONING↔WAITING 状态机。不调 LLM、不接 daemon
//! 主循环（那是 WP4 / WP7，需 kent 对齐 + 真机验）。
//!
//! 设计要点：时钟通过 [`ReasonContext::now_ms`] 注入（不在求值里调 `SystemTime::now`），
//! 既符合协议「Agent 主动感知世界快照」的语义，也让 time_based trigger 可确定性单测。

use crate::config::LlmConfig;
use agentx_soul::model_access::client::{LlmChatMessage, LlmClient};
use agentx_soul::model_access::routing::{LlmRoutingConfig, Scenario};
use crate::config::LlmRoutingSidecarExt;

// WP-7 Slice 5：纯引擎已迁 agentx-soul::drive；此处 re-export 保旧路径 crate::self_drive::X 零改。
pub use agentx_soul::drive::*;

// ===== WP4b：真 LLM 规划器（复用现有 LlmClient，不另起炉灶）=====
// kent 2026-05-31 拍：StatePlanner 适配器包 crate::llm::LlmClient——同一模型客户端的
// 「状态规划」用法（区别于 conversation.rs 的「对话回复」用法）。拆成可测的纯函数
// （prompt 构造 + StateOp[] 解析）+ 薄 glue（block_on complete_chat；api_key 从明文 llm.json 读取）。

/// 状态规划器 system prompt（固定角色与铁律）。
pub fn state_planner_system_prompt() -> String {
    "你是 AgentX 自主运行时的状态规划器(StatePlanner)。根据 goal 与世界状态快照,产出一组 StateOp 建议来推进目标。\n\
     铁律:\n\
     1. 你只提建议,不执行;是否采纳、执行顺序、重试/回滚都由 agent 决定。\n\
     2. 严格遵守 constraints:最多 max_ops 条;若给了 allowed_ops 只用其中类型;绝不触及 forbidden_fields 列出的字段。\n\
     3. 只输出 JSON,不要任何多余文字或解释外的内容,形如:\n\
     {\"ops\":[{\"op_id\":\"o1\",\"type\":\"read|create|update|delete|query\",\"target\":\"实体id或类型\",\"patch\":{\"set\":{\"field\":\"value\"}}}],\"reasoning\":\"简述\",\"confidence\":0.0}"
        .to_string()
}

/// 构造规划器对话消息（纯函数,可测）：system 角色 + user(goal + 状态快照 + 约束)。
pub fn build_planner_messages(
    goal: &str,
    ctx: &ReasonContext,
    constraints: &PlanConstraints,
) -> Vec<LlmChatMessage> {
    let snapshot: serde_json::Map<String, serde_json::Value> = ctx
        .current
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let user = serde_json::json!({
        "goal": goal,
        "state_snapshot": snapshot,
        "constraints": {
            "max_ops": constraints.max_ops,
            "allowed_ops": constraints.allowed_ops,
            "forbidden_fields": constraints.forbidden_fields,
            "risk_budget": format!("{:?}", constraints.risk_budget).to_lowercase(),
            "require_l5_review": constraints.require_l5_review,
            "blocked_steps": constraints.blocked_steps,
        },
    });
    vec![
        LlmChatMessage::system(state_planner_system_prompt()),
        LlmChatMessage::user(user.to_string()),
    ]
}

/// 剥离 ```json / ``` 代码围栏，返回纯 JSON 文本。
fn strip_code_fences(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        return rest.trim_end_matches("```").trim().to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        return rest.trim_end_matches("```").trim().to_string();
    }
    trimmed.to_string()
}

/// 解析模型返回为 LlmPlan（纯函数,可测）。容忍两种形态：
/// 1. `{"ops":[...],"reasoning":...,"confidence":...}`；2. 裸数组 `[{op}...]`。
/// 解析得到的 plan 仍会经 `Reasoner::decide` 按约束过滤——这里只负责把文本变结构。
pub fn parse_plan_response(content: &str) -> Result<LlmPlan, String> {
    let cleaned = strip_code_fences(content);
    if cleaned.is_empty() {
        return Err("empty planner response".to_string());
    }
    let value: serde_json::Value =
        serde_json::from_str(&cleaned).map_err(|e| format!("planner response not JSON: {e}"))?;
    match value {
        serde_json::Value::Array(_) => {
            let ops: Vec<StateOp> = serde_json::from_value(value)
                .map_err(|e| format!("planner ops array parse failed: {e}"))?;
            Ok(LlmPlan {
                ops,
                reasoning: None,
                confidence: None,
            })
        }
        serde_json::Value::Object(_) => {
            serde_json::from_value(value).map_err(|e| format!("planner plan parse failed: {e}"))
        }
        _ => Err("planner response must be a JSON object or array".to_string()),
    }
}

/// 真 LLM 规划器：复用 `crate::llm::LlmClient`（与 IM 回复路径同一模型 transport），
/// 用「状态规划」prompt + StateOp[] 解析实现 [`StatePlanner`]。**只产建议**，采纳由
/// [`Reasoner::decide`] + [`DecisionGate`] 决定。
/// api_key 来自 LlmConfig（明文 sidecar llm.json），无 vault 依赖。
pub struct LlmStatePlanner {
    config: LlmConfig,
}

impl LlmStatePlanner {
    pub fn new(config: LlmConfig) -> Self {
        Self { config }
    }
}

impl StatePlanner for LlmStatePlanner {
    async fn plan(
        &self,
        goal: &str,
        ctx: &ReasonContext,
        constraints: &PlanConstraints,
    ) -> Result<LlmPlan, String> {
        // 路由优先：尝试从 storage_path 读 llm_routing.json 按 Reasoning 场景选 profile；
        // storage_path 从 config 中不可直达（LlmStatePlanner 只持 LlmConfig），
        // 故以 AGENTX_HOME / HOME/.agentx 环境变量推导 home，与 resolve_api_key 路径一致。
        let home_dir = std::env::var("AGENTX_HOME")
            .or_else(|_| std::env::var("HOME").map(|h| format!("{h}/.agentx")))
            .ok();
        let network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> = std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());
        // OAuth profiles store tokens in 0600 sidecar files; LlmClient only sees api_key.
        // Must materialize (oauth access_token → api_key + model id normalize) before call —
        // same path as runtime.rs resilient_for / llm_profiles::test_profile.
        let client = if let Some(ref home_str) = home_dir {
            let home = std::path::Path::new(home_str);
            if let Some(routing) = LlmRoutingConfig::load_from_sidecar(home) {
                let routing = crate::llm_profiles::materialize_routing_for_scenario(
                    home,
                    &routing,
                    Scenario::Reasoning,
                )
                .map_err(|e| e.to_string())?;
                LlmClient::for_scenario(
                    &routing,
                    Scenario::Reasoning,
                    std::sync::Arc::clone(&network),
                )
                .map_err(|e| e.to_string())?
            } else {
                let ep = crate::llm_profiles::materialize_endpoint_for_request(home, &self.config)
                    .map_err(|e| e.to_string())?;
                LlmClient::new(ep, std::sync::Arc::clone(&network)).map_err(|e| e.to_string())?
            }
        } else {
            // No AGENTX_HOME: best-effort model normalize only (no oauth file).
            let mut ep = self.config.clone();
            ep.model = crate::llm_profiles::normalize_provider_model(&ep.base_url, &ep.model);
            LlmClient::new(ep, network).map_err(|e| e.to_string())?
        };
        let messages = build_planner_messages(goal, ctx, constraints);
        let completion = client
            .complete_chat(&messages, &[])
            .await
            .map_err(|e| e.to_string())?;
        parse_plan_response(&completion.content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn ctx(now_ms: u64) -> ReasonContext {
        ReasonContext::new(now_ms)
    }

    #[test]
    fn equals_trigger_fires_only_on_match() {
        let t = ReasonTrigger::new(
            "t-eq",
            TriggerKind::StateChange,
            TriggerCondition::field("order", "status", CompareOp::Equals, json!("paid")),
            TriggerAction::StartReasoning,
        );
        assert!(t.evaluate(&ctx(0).with_current("order", "status", json!("paid"))));
        assert!(!t.evaluate(&ctx(0).with_current("order", "status", json!("pending"))));
        // 字段缺失 → 不命中。
        assert!(!t.evaluate(&ctx(0)));
    }

    #[test]
    fn not_equals_trigger() {
        let t = ReasonTrigger::new(
            "t-ne",
            TriggerKind::StateMonitor,
            TriggerCondition::field("agent", "status", CompareOp::NotEquals, json!("healthy")),
            TriggerAction::Notify,
        );
        assert!(t.evaluate(&ctx(0).with_current("agent", "status", json!("degraded"))));
        assert!(!t.evaluate(&ctx(0).with_current("agent", "status", json!("healthy"))));
    }

    #[test]
    fn changed_trigger_compares_previous_to_current() {
        let t = ReasonTrigger::new(
            "t-chg",
            TriggerKind::StateChange,
            TriggerCondition::changed("order", "status"),
            TriggerAction::StartReasoning,
        );
        // previous != current → 命中。
        let c = ctx(0)
            .with_previous("order", "status", json!("pending"))
            .with_current("order", "status", json!("paid"));
        assert!(t.evaluate(&c));
        // previous == current → 不命中。
        let c2 = ctx(0)
            .with_previous("order", "status", json!("paid"))
            .with_current("order", "status", json!("paid"));
        assert!(!t.evaluate(&c2));
    }

    #[test]
    fn numeric_greater_and_less_than() {
        let gt = ReasonTrigger::new(
            "t-gt",
            TriggerKind::StateMonitor,
            TriggerCondition::field("cpu", "load", CompareOp::GreaterThan, json!(0.8)),
            TriggerAction::StartReasoning,
        );
        assert!(gt.evaluate(&ctx(0).with_current("cpu", "load", json!(0.95))));
        assert!(!gt.evaluate(&ctx(0).with_current("cpu", "load", json!(0.5))));
        // 非数值 → 不命中（不 panic）。
        assert!(!gt.evaluate(&ctx(0).with_current("cpu", "load", json!("high"))));

        let lt = ReasonTrigger::new(
            "t-lt",
            TriggerKind::StateMonitor,
            TriggerCondition::field("product", "price", CompareOp::LessThan, json!(100)),
            TriggerAction::Notify,
        );
        assert!(lt.evaluate(&ctx(0).with_current("product", "price", json!(80))));
        assert!(!lt.evaluate(&ctx(0).with_current("product", "price", json!(120))));
    }

    #[test]
    fn contains_string_and_array() {
        let s = ReasonTrigger::new(
            "t-cs",
            TriggerKind::Event,
            TriggerCondition::field("msg", "body", CompareOp::Contains, json!("urgent")),
            TriggerAction::StartReasoning,
        );
        assert!(s.evaluate(&ctx(0).with_current("msg", "body", json!("this is urgent now"))));
        assert!(!s.evaluate(&ctx(0).with_current("msg", "body", json!("all good"))));

        let a = ReasonTrigger::new(
            "t-ca",
            TriggerKind::Event,
            TriggerCondition::field("goals", "tags", CompareOp::Contains, json!("deploy")),
            TriggerAction::StartReasoning,
        );
        assert!(a.evaluate(&ctx(0).with_current("goals", "tags", json!(["build", "deploy"]))));
        assert!(!a.evaluate(&ctx(0).with_current("goals", "tags", json!(["build", "test"]))));
    }

    #[test]
    fn time_based_fires_after_interval_only() {
        let t = ReasonTrigger::new(
            "t-periodic",
            TriggerKind::Periodic,
            TriggerCondition::periodic(60_000),
            TriggerAction::StartReasoning,
        );
        // 从未 fire（last=0），now=30s < 60s → 不命中。
        assert!(!t.evaluate(&ctx(30_000)));
        // now=60s >= 60s → 命中。
        assert!(t.evaluate(&ctx(60_000)));
        // 设了 last_fired=60s，now=90s（差 30s < 60s）→ 不命中。
        let mut c = ctx(90_000);
        c.last_fired_ms.insert("t-periodic".to_string(), 60_000);
        assert!(!t.evaluate(&c));
        // last_fired=60s，now=120s（差 60s）→ 命中。
        let mut c2 = ctx(120_000);
        c2.last_fired_ms.insert("t-periodic".to_string(), 60_000);
        assert!(t.evaluate(&c2));
    }

    #[test]
    fn disabled_trigger_never_fires() {
        let mut t = ReasonTrigger::new(
            "t-off",
            TriggerKind::StateChange,
            TriggerCondition::field("order", "status", CompareOp::Equals, json!("paid")),
            TriggerAction::StartReasoning,
        );
        t.enabled = false;
        assert!(!t.evaluate(&ctx(0).with_current("order", "status", json!("paid"))));
    }

    #[test]
    fn expression_only_does_not_execute_in_wp1() {
        // 安全：自定义表达式 WP1 不执行任意代码，恒 false。
        let t = ReasonTrigger::new(
            "t-expr",
            TriggerKind::StateMonitor,
            TriggerCondition {
                entity: None,
                field: None,
                operator: None,
                value: None,
                interval_ms: None,
                expression: Some("order.status == 'paid'".to_string()),
            },
            TriggerAction::StartReasoning,
        );
        assert!(!t.evaluate(&ctx(0)));
    }

    #[test]
    fn engine_starts_waiting_and_transitions_on_fire() {
        let mut engine = SelfDriveEngine::new();
        assert_eq!(engine.state(), ReasoningState::Waiting);
        engine.register(ReasonTrigger::new(
            "t1",
            TriggerKind::StateChange,
            TriggerCondition::field("order", "status", CompareOp::Equals, json!("paid")),
            TriggerAction::StartReasoning,
        ));

        // 不满足 → 留在 WAITING，无命中。
        let fired = engine.tick(&ctx(0).with_current("order", "status", json!("pending")));
        assert!(fired.is_empty());
        assert_eq!(engine.state(), ReasoningState::Waiting);

        // 满足 → 命中并转 REASONING。
        let fired = engine.tick(&ctx(1).with_current("order", "status", json!("paid")));
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].trigger_id, "t1");
        assert_eq!(fired[0].action, TriggerAction::StartReasoning);
        assert_eq!(engine.state(), ReasoningState::Reasoning);

        // 推理完成 → 回 WAITING。
        engine.complete_reasoning();
        assert_eq!(engine.state(), ReasoningState::Waiting);
    }

    #[test]
    fn notify_action_does_not_enter_reasoning() {
        let mut engine = SelfDriveEngine::new();
        engine.register(ReasonTrigger::new(
            "t-notify",
            TriggerKind::StateMonitor,
            TriggerCondition::field("agent", "status", CompareOp::NotEquals, json!("healthy")),
            TriggerAction::Notify,
        ));
        let fired = engine.tick(&ctx(0).with_current("agent", "status", json!("degraded")));
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].action, TriggerAction::Notify);
        // notify 不进 REASONING。
        assert_eq!(engine.state(), ReasoningState::Waiting);
    }

    #[test]
    fn set_triggers_preserves_last_fired_for_periodic() {
        let mut engine = SelfDriveEngine::new();
        engine.register(ReasonTrigger::new(
            "p1",
            TriggerKind::Periodic,
            TriggerCondition::periodic(60_000),
            TriggerAction::StartReasoning,
        ));
        // now=60s 首次命中,记 last_fired=60s。
        assert_eq!(engine.tick(&ctx(60_000)).len(), 1);
        engine.complete_reasoning();
        // 热刷新触发集(同 id)——last_fired 应保留。
        engine.set_triggers(vec![ReasonTrigger::new(
            "p1",
            TriggerKind::Periodic,
            TriggerCondition::periodic(60_000),
            TriggerAction::StartReasoning,
        )]);
        // now=90s(距上次 fire 30s<60s)→ 不应因刷新而重新命中。
        assert!(engine.tick(&ctx(90_000)).is_empty());
        // now=120s(距 60s)→ 命中。
        assert_eq!(engine.tick(&ctx(120_000)).len(), 1);
    }

    #[test]
    fn engine_tracks_last_fired_for_periodic() {
        let mut engine = SelfDriveEngine::new();
        engine.register(ReasonTrigger::new(
            "t-p",
            TriggerKind::Periodic,
            TriggerCondition::periodic(60_000),
            TriggerAction::StartReasoning,
        ));
        // now=60s 首次命中。
        let fired = engine.tick(&ctx(60_000));
        assert_eq!(fired.len(), 1);
        engine.complete_reasoning();
        // now=90s（距上次 fire 30s < 60s）→ 引擎用内部 last_fired，不再命中。
        let fired = engine.tick(&ctx(90_000));
        assert!(fired.is_empty());
        // now=120s（距 60s）→ 再命中。
        let fired = engine.tick(&ctx(120_000));
        assert_eq!(fired.len(), 1);
    }

    #[test]
    fn reason_trigger_serde_round_trip() {
        let t = ReasonTrigger::new(
            "t-serde",
            TriggerKind::GoalDriven,
            TriggerCondition::field("order", "status", CompareOp::Equals, json!("paid")),
            TriggerAction::StartReasoning,
        );
        let s = serde_json::to_string(&t).unwrap();
        let back: ReasonTrigger = serde_json::from_str(&s).unwrap();
        assert_eq!(t, back);
        // snake_case 枚举序列化校验。
        assert!(s.contains("\"goal_driven\""));
        assert!(s.contains("\"start_reasoning\""));
        assert!(s.contains("\"equals\""));
    }

    #[test]
    fn enabled_defaults_true_on_deserialize() {
        // 不带 enabled 字段反序列化 → 默认 true。
        let s = r#"{"trigger_id":"x","kind":"timer","condition":{"interval_ms":1000},"action":"notify"}"#;
        let t: ReasonTrigger = serde_json::from_str(s).unwrap();
        assert!(t.enabled);
    }

    // ===== WP4 单测（StateOp 规划 + agent 自主采纳）=====

    struct MockPlanner {
        plan: LlmPlan,
    }
    impl StatePlanner for MockPlanner {
        async fn plan(
            &self,
            _goal: &str,
            _ctx: &ReasonContext,
            _c: &PlanConstraints,
        ) -> Result<LlmPlan, String> {
            Ok(self.plan.clone())
        }
    }

    fn op(id: &str, t: StateOpType, target: &str) -> StateOp {
        StateOp::new(id, t, target)
    }

    fn reasoner_with(ops: Vec<StateOp>) -> Reasoner<MockPlanner> {
        Reasoner::new(MockPlanner {
            plan: LlmPlan {
                ops,
                reasoning: None,
                confidence: None,
            },
        })
    }

    #[tokio::test]
    async fn agent_adopts_valid_ops_within_constraints() {
        let r = reasoner_with(vec![
            op("o1", StateOpType::Read, "order#1"),
            op("o2", StateOpType::Query, "order"),
        ]);
        let out = r
            .reason("goal", &ReasonContext::new(0), &PlanConstraints::default())
            .await
            .unwrap();
        assert_eq!(out.adopted.len(), 2);
        assert!(out.rejected.is_empty());
        assert!(out.needs_decision.is_empty());
    }

    #[tokio::test]
    async fn agent_rejects_ops_over_max() {
        let r = reasoner_with(vec![
            op("o1", StateOpType::Read, "x"),
            op("o2", StateOpType::Read, "x"),
            op("o3", StateOpType::Read, "x"),
        ]);
        let c = PlanConstraints {
            max_ops: 2,
            ..Default::default()
        };
        let out = r.reason("g", &ReasonContext::new(0), &c).await.unwrap();
        assert_eq!(out.adopted.len(), 2);
        assert_eq!(out.rejected.len(), 1);
        assert!(out.rejected[0].reason.contains("max_ops"));
    }

    #[tokio::test]
    async fn agent_rejects_disallowed_op_type() {
        let r = reasoner_with(vec![
            op("o1", StateOpType::Delete, "x"),
            op("o2", StateOpType::Read, "x"),
        ]);
        let c = PlanConstraints {
            allowed_ops: Some(vec![StateOpType::Read, StateOpType::Query]),
            ..Default::default()
        };
        let out = r.reason("g", &ReasonContext::new(0), &c).await.unwrap();
        assert_eq!(out.adopted.len(), 1);
        assert_eq!(out.adopted[0].op_id, "o2");
        assert_eq!(out.rejected.len(), 1);
        assert!(out.rejected[0].reason.contains("not in allowed_ops"));
    }

    #[tokio::test]
    async fn agent_rejects_forbidden_field() {
        let mut set = HashMap::new();
        set.insert("balance".to_string(), json!(1000));
        let patch = StatePatch {
            set: Some(set),
            ..Default::default()
        };
        let op_bad = op("o1", StateOpType::Update, "account#1").with_patch(patch);
        let r = reasoner_with(vec![op_bad]);
        let c = PlanConstraints {
            forbidden_fields: vec!["balance".to_string()],
            ..Default::default()
        };
        let out = r.reason("g", &ReasonContext::new(0), &c).await.unwrap();
        assert!(out.adopted.is_empty());
        assert_eq!(out.rejected.len(), 1);
        assert!(out.rejected[0].reason.contains("forbidden field"));
    }

    #[tokio::test]
    async fn agent_flags_high_risk_delete_for_l5_decision() {
        let r = reasoner_with(vec![
            op("o1", StateOpType::Delete, "order#1"),
            op("o2", StateOpType::Read, "order#1"),
        ]);
        let out = r
            .reason("g", &ReasonContext::new(0), &PlanConstraints::default())
            .await
            .unwrap();
        assert_eq!(out.adopted.len(), 2);
        // delete=High → 进 needs_decision（WP5 据此发 DecisionRequest）。
        assert_eq!(out.needs_decision, vec!["o1".to_string()]);
    }

    #[test]
    fn state_op_serde_uses_type_rename() {
        let o = op("o1", StateOpType::Update, "order#1");
        let s = serde_json::to_string(&o).unwrap();
        assert!(s.contains("\"type\":\"update\""), "got: {s}");
        let back: StateOp = serde_json::from_str(&s).unwrap();
        assert_eq!(o, back);
    }

    #[test]
    fn risk_level_mapping() {
        assert_eq!(op("a", StateOpType::Delete, "x").risk_level(), RiskLevel::High);
        assert_eq!(
            op("a", StateOpType::Update, "x").risk_level(),
            RiskLevel::Medium
        );
        assert_eq!(op("a", StateOpType::Read, "x").risk_level(), RiskLevel::Low);
    }

    // ===== WP5 单测（L5 DecisionRequest 高风险门）=====

    #[test]
    fn gate_holds_high_risk_and_passes_others() {
        let gate = DecisionGate::default();
        let adopted = vec![
            op("o1", StateOpType::Delete, "order#1"), // High → 挂起
            op("o2", StateOpType::Update, "order#1"), // Medium → 可执行
            op("o3", StateOpType::Read, "order#1"),   // Low → 可执行
        ];
        let gated = gate.gate(&adopted, "seed-1");
        assert_eq!(gated.executable.len(), 2);
        assert_eq!(gated.pending.len(), 1);
        let (held_op, req) = &gated.pending[0];
        assert_eq!(held_op.op_id, "o1");
        assert_eq!(req.op_id, "o1");
        assert_eq!(req.decision_type, DecisionType::Approval);
        assert_eq!(req.risk_level, RiskLevel::High);
        // 默认超时安全拒：拿不到人类决策就不执行高风险。
        assert_eq!(req.default_action, DecisionDefault::Reject);
        // decision_id 由 seed+op_id 确定性派生。
        assert_eq!(req.decision_id, "seed-1-o1");
    }

    #[test]
    fn gate_auto_approves_high_risk_under_operator_profile() {
        let gate = DecisionGate {
            auto_approve_high_risk: true,
            ..Default::default()
        };
        let adopted = vec![op("o1", StateOpType::Delete, "order#1")];
        let gated = gate.gate(&adopted, "seed");
        // operator 档放行 → 高风险直接可执行,无 pending。
        assert_eq!(gated.executable.len(), 1);
        assert!(gated.pending.is_empty());
    }

    #[test]
    fn decision_request_serde_round_trip() {
        let req = DecisionRequest {
            decision_id: "d1".to_string(),
            op_id: "o1".to_string(),
            decision_type: DecisionType::Approval,
            risk_level: RiskLevel::High,
            summary: "high-risk Delete on order#1".to_string(),
            timeout_ms: 300_000,
            default_action: DecisionDefault::Reject,
        };
        let s = serde_json::to_string(&req).unwrap();
        assert!(s.contains("\"type\":\"approval\""), "got: {s}");
        assert!(s.contains("\"default_action\":\"reject\""), "got: {s}");
        let back: DecisionRequest = serde_json::from_str(&s).unwrap();
        assert_eq!(req, back);
    }

    // ===== WP4b 单测（规划 prompt 构造 + StateOp[] 解析，纯函数）=====

    #[test]
    fn build_planner_messages_carries_goal_snapshot_constraints() {
        let ctx = ReasonContext::new(0).with_current("order", "status", json!("pending"));
        let c = PlanConstraints {
            max_ops: 3,
            allowed_ops: Some(vec![StateOpType::Read, StateOpType::Update]),
            forbidden_fields: vec!["balance".to_string()],
            ..Default::default()
        };
        let msgs = build_planner_messages("advance order", &ctx, &c);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "system");
        assert!(msgs[0].content.contains("StateOp"));
        assert!(msgs[0].content.contains("只提建议") || msgs[0].content.contains("只输出 JSON"));
        assert_eq!(msgs[1].role, "user");
        assert!(msgs[1].content.contains("advance order"));
        assert!(msgs[1].content.contains("order.status"));
        assert!(msgs[1].content.contains("max_ops"));
        assert!(msgs[1].content.contains("balance"));
    }

    #[test]
    fn parse_plan_response_object_form() {
        let resp = r#"{"ops":[{"op_id":"o1","type":"update","target":"order#1","patch":{"set":{"status":"paid"}}}],"reasoning":"pay it","confidence":0.8}"#;
        let plan = parse_plan_response(resp).unwrap();
        assert_eq!(plan.ops.len(), 1);
        assert_eq!(plan.ops[0].op_type, StateOpType::Update);
        assert_eq!(plan.confidence, Some(0.8));
    }

    #[test]
    fn parse_plan_response_strips_json_fences() {
        let resp = "```json\n{\"ops\":[{\"op_id\":\"o1\",\"type\":\"read\",\"target\":\"order#1\"}]}\n```";
        let plan = parse_plan_response(resp).unwrap();
        assert_eq!(plan.ops.len(), 1);
        assert_eq!(plan.ops[0].op_type, StateOpType::Read);
    }

    #[test]
    fn parse_plan_response_bare_array_form() {
        let resp = r#"[{"op_id":"o1","type":"query","target":"orders"}]"#;
        let plan = parse_plan_response(resp).unwrap();
        assert_eq!(plan.ops.len(), 1);
        assert_eq!(plan.ops[0].op_type, StateOpType::Query);
        assert_eq!(plan.reasoning, None);
    }

    #[test]
    fn parse_plan_response_rejects_junk() {
        assert!(parse_plan_response("not json at all").is_err());
        assert!(parse_plan_response("").is_err());
    }

    #[test]
    fn parsed_plan_still_filtered_by_agent_decide() {
        // WP4b 解析出的 plan 含一个触 forbidden_field 的 op，WP4 decide() 必须拦下——
        // 证明「LLM 出什么，agent 的确定性采纳层兜底」。
        let resp = r#"{"ops":[
            {"op_id":"ok","type":"read","target":"order#1"},
            {"op_id":"bad","type":"update","target":"account#1","patch":{"set":{"balance":0}}}
        ]}"#;
        let plan = parse_plan_response(resp).unwrap();
        let c = PlanConstraints {
            forbidden_fields: vec!["balance".to_string()],
            ..Default::default()
        };
        let out = Reasoner::<MockPlanner>::decide(&plan, &c);
        assert_eq!(out.adopted.len(), 1);
        assert_eq!(out.adopted[0].op_id, "ok");
        assert_eq!(out.rejected.len(), 1);
        assert!(out.rejected[0].reason.contains("forbidden field"));
    }
}

#[cfg(test)]
mod self_driving_level_tests {
    use super::*;

    /// L1 基线能力（waiting + 至少一个 trigger），后续测试在此之上叠加。
    fn l1_profile() -> SelfDrivingProfile {
        SelfDrivingProfile {
            has_waiting: true,
            trigger_kinds: vec![TriggerKind::Periodic],
            ..Default::default()
        }
    }

    /// L2 基线（L1 + 目标/计划/IDLE/自主决策四件齐）。
    fn l2_profile() -> SelfDrivingProfile {
        SelfDrivingProfile {
            has_goal_mgmt: true,
            has_plan_mgmt: true,
            has_idle_check: true,
            has_autonomous_decision: true,
            ..l1_profile()
        }
    }

    #[test]
    fn passive_no_waiting_is_l0() {
        // 不持续运行/不监听世界 = V5.0 L0（对话机器人），不符合标准。
        let p = SelfDrivingProfile {
            has_waiting: false,
            trigger_kinds: vec![TriggerKind::Periodic],
            ..Default::default()
        };
        assert_eq!(p.assess(), SelfDrivingLevel::L0);
    }

    #[test]
    fn waiting_without_any_trigger_is_l0() {
        // 有 WAITING 但无任何触发器 = 不能在条件满足时自主行动 → 仍 L0。
        let p = SelfDrivingProfile {
            has_waiting: true,
            trigger_kinds: vec![],
            ..Default::default()
        };
        assert_eq!(p.assess(), SelfDrivingLevel::L0);
    }

    #[test]
    fn waiting_with_trigger_is_l1() {
        assert_eq!(l1_profile().assess(), SelfDrivingLevel::L1);
    }

    #[test]
    fn partial_l2_capabilities_stay_l1() {
        // 只有目标管理、缺计划/IDLE/决策 → 未达 L2，仍 L1。
        let p = SelfDrivingProfile {
            has_goal_mgmt: true,
            ..l1_profile()
        };
        assert_eq!(p.assess(), SelfDrivingLevel::L1);
    }

    #[test]
    fn all_l2_capabilities_is_l2() {
        assert_eq!(l2_profile().assess(), SelfDrivingLevel::L2);
    }

    #[test]
    fn l2_with_only_learning_stays_l2() {
        // L3 要求学习闭环「与」状态监控同时具备，缺其一不升 L3。
        let p = SelfDrivingProfile {
            has_learning_loop: true,
            ..l2_profile()
        };
        assert_eq!(p.assess(), SelfDrivingLevel::L2);
    }

    #[test]
    fn l2_plus_learning_and_monitoring_is_l3() {
        let p = SelfDrivingProfile {
            has_learning_loop: true,
            has_self_monitoring: true,
            ..l2_profile()
        };
        assert_eq!(p.assess(), SelfDrivingLevel::L3);
    }

    #[test]
    fn learning_without_l2_base_is_not_l3() {
        // 学习/监控不能跳过 L2 基座直接 L3：缺计划/IDLE/决策只能 L1。
        let p = SelfDrivingProfile {
            has_learning_loop: true,
            has_self_monitoring: true,
            ..l1_profile()
        };
        assert_eq!(p.assess(), SelfDrivingLevel::L1);
    }

    #[test]
    fn current_runtime_profile_assesses_as_l3() {
        // 当前 daemon 实际装配能力（诚实投影）：L2 基座（waiting+triggers+目标/计划/IDLE/决策）
        // + 学习闭环（from_cycle_report→evaluate）+ 状态监控（observe_trace_and_detect 跨周期）
        // 全部真接自驱主循环 → L3。
        assert_eq!(
            SelfDrivingProfile::current_runtime().assess(),
            SelfDrivingLevel::L3
        );
    }

    #[test]
    fn level_serializes_to_v5_wire_format() {
        // V5.0 线格式 'L0'|'L1'|'L2'|'L3'，注册/heartbeat 上报需精确匹配。
        assert_eq!(
            serde_json::to_string(&SelfDrivingLevel::L2).unwrap(),
            "\"L2\""
        );
        assert_eq!(
            serde_json::from_str::<SelfDrivingLevel>("\"L3\"").unwrap(),
            SelfDrivingLevel::L3
        );
    }

    #[test]
    fn l0_is_rejected_for_registration() {
        // L0 禁止注册（V5.0 商业化要求），最低 L1 可注册。
        assert!(!SelfDrivingLevel::L0.is_registrable());
        assert!(SelfDrivingLevel::L1.is_registrable());
        assert!(SelfDrivingLevel::L2.is_registrable());
        assert!(SelfDrivingLevel::L3.is_registrable());
    }
}

