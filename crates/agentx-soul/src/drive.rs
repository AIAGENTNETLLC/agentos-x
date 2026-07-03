//! V3.2 Agent 自主驱动回路引擎（WP-7 Slice 5：从 product/self_drive.rs 迁入 agentx-soul::drive）。
//!
//! 纯策略灵魂层：Trigger 类型/条件求值器/REASONING↔WAITING 状态机/StateOp 规划+采纳/
//! StatePlanner trait/L5 DecisionGate。**不碰 process/reqwest/fs**（依赖铁律·见架构护栏）。
//! 具体 LLM 规划器 LlmStatePlanner（构造网络客户端）留 product 侧实现本模块的 StatePlanner trait。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;


/// Trigger 类型（协议 `ReasonTrigger.type` 与 `SelfDrivingTrigger.type` 合集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    StateChange,
    Event,
    Timer,
    External,
    GoalDriven,
    PlanDriven,
    StateMonitor,
    Periodic,
    Optimization,
}

/// V5.0 自驱能力等级（`AGENT_BUILD_STANDARD.md:653` 线格式 `'L0'|'L1'|'L2'|'L3'`）。
///
/// **不是 kill-switch**：V3.2 always-on 主动循环不变；level 是能力等级的诚实投影 +
/// 注册声明 / heartbeat 上报 / 计费维度。L0 仅作「拒绝注册」判定值，**绝不作 daemon 运行档**。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelfDrivingLevel {
    L0,
    L1,
    L2,
    L3,
}

impl SelfDrivingLevel {
    /// V5.0 商业化要求：必须 ≥ L1 才允许在平台注册；L0（对话机器人）不视为 Agent。
    pub fn is_registrable(&self) -> bool {
        !matches!(self, SelfDrivingLevel::L0)
    }

    /// V5.0 线格式等级串（'L0'|'L1'|'L2'|'L3'）。注册/manifest/heartbeat 上报用——
    /// 让声明值由 [`SelfDrivingProfile::current_runtime`]+[`assess`] 真派生，不再硬编码字面量。
    pub fn as_wire_str(&self) -> &'static str {
        match self {
            SelfDrivingLevel::L0 => "L0",
            SelfDrivingLevel::L1 => "L1",
            SelfDrivingLevel::L2 => "L2",
            SelfDrivingLevel::L3 => "L3",
        }
    }
}

/// Agent 自驱能力画像（V5.0 `SelfDrivingProfile`）。各 flag = daemon **实际装配**的能力，
/// [`SelfDrivingProfile::assess`] 据此诚实推断等级——声明值不得超过自评估上限，
/// 杜绝「声明 L3 实为 L1」骗计费。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SelfDrivingProfile {
    /// 持续运行 + WAITING 监听世界变化（L1 基线）。
    pub has_waiting: bool,
    /// 已装配的触发器类型（L1 要求至少一个）。
    #[serde(default)]
    pub trigger_kinds: Vec<TriggerKind>,
    /// 目标管理：设定/追踪/达成/放弃（L2）。
    pub has_goal_mgmt: bool,
    /// 计划管理：生成/执行/调整/中止（L2）。
    pub has_plan_mgmt: bool,
    /// IDLE 自检（L2）。
    pub has_idle_check: bool,
    /// 自主决策：是否需 LLM / 选范式（L2）。
    pub has_autonomous_decision: bool,
    /// 自主学习闭环：经验→知识，避免重复犯错（L3）。
    pub has_learning_loop: bool,
    /// 状态监控：异常检测/主动修复/风险预防（L3）。
    pub has_self_monitoring: bool,
}

impl SelfDrivingProfile {
    /// 据实际装配能力诚实推断可达等级（V5.0 `AGENT_BUILD_STANDARD.md:612-638`）。
    pub fn assess(&self) -> SelfDrivingLevel {
        // L0：不持续运行/不监听，或无任何触发器 → 不视为 Agent。
        if !self.has_waiting || self.trigger_kinds.is_empty() {
            return SelfDrivingLevel::L0;
        }
        // L2 基座：目标 + 计划 + IDLE + 自主决策四件齐。
        let l2_base = self.has_goal_mgmt
            && self.has_plan_mgmt
            && self.has_idle_check
            && self.has_autonomous_decision;
        if !l2_base {
            return SelfDrivingLevel::L1;
        }
        // L3：在 L2 基座上「同时」具备学习闭环与状态监控。
        if self.has_learning_loop && self.has_self_monitoring {
            SelfDrivingLevel::L3
        } else {
            SelfDrivingLevel::L2
        }
    }

    /// 当前 daemon 编译期实际装配的能力（诚实投影，单一事实点）。
    ///
    /// 现状（诚实投影）：always-on WAITING + Periodic/GoalDriven 触发 + 目标(agent_tasks) +
    /// 计划(LlmStatePlanner) + IDLE(builtin-periodic) + 自主决策(Reasoner/DecisionGate) [L2 基座]
    /// + **学习闭环**(B5：run_self_drive_reasoning 每轮 from_cycle_report→evaluate→存 Semantic 教训)
    /// + **状态监控**(B5：observe_trace_and_detect 跨周期近窗 detect_anomalies→存 Semantic 预警+升 L5)
    /// → **L3**（学习闭环「与」状态监控同时真接自驱主循环）。
    pub fn current_runtime() -> Self {
        Self {
            has_waiting: true,
            trigger_kinds: vec![TriggerKind::Periodic, TriggerKind::GoalDriven],
            has_goal_mgmt: true,
            has_plan_mgmt: true,
            has_idle_check: true,
            has_autonomous_decision: true,
            // 诚实投影：学习闭环已接 daemon 自驱 reasoning cycle（B5·真接非占位）。
            has_learning_loop: true,
            // 诚实投影：状态监控已接自驱主循环（B5·跨周期近窗异常检测·真接非占位）。
            has_self_monitoring: true,
        }
    }
}

/// 条件比较算子（协议 `condition.operator`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    Equals,
    NotEquals,
    GreaterThan,
    LessThan,
    Contains,
    /// 与上一轮快照相比该字段发生变化。
    Changed,
}

/// 触发后动作（协议 `condition.action` / `SelfDrivingTrigger.action`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerAction {
    /// 进入 REASONING 态主动推理。
    StartReasoning,
    /// 仅通知，不改变推理状态。
    Notify,
    /// 直接执行既定计划。
    ExecutePlan,
}

/// 触发条件。三种形态（互斥按优先级判定）：
/// 1. time_based：设了 `interval_ms`，距该 trigger 上次 fire 超过 interval 即触发；
/// 2. field-based：`entity` + `field` + `operator`（+ `value`）对当前/上轮快照求值；
/// 3. `expression`：协议允许的自定义表达式——WP1 **不执行任意代码**（安全），仅保留字段，
///    求值恒为 false 并在 [`ReasonTrigger::evaluate`] 注释处说明，待后续 WP 落安全子集解析器。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerCondition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<CompareOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    /// time_based 周期（毫秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_ms: Option<u64>,
    /// 自定义表达式（WP1 暂不执行）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
}

impl TriggerCondition {
    /// 便捷构造 field-based 条件。
    pub fn field(entity: &str, field: &str, operator: CompareOp, value: serde_json::Value) -> Self {
        Self {
            entity: Some(entity.to_string()),
            field: Some(field.to_string()),
            operator: Some(operator),
            value: Some(value),
            interval_ms: None,
            expression: None,
        }
    }

    /// 便捷构造 `changed` 条件（不需 value）。
    pub fn changed(entity: &str, field: &str) -> Self {
        Self {
            entity: Some(entity.to_string()),
            field: Some(field.to_string()),
            operator: Some(CompareOp::Changed),
            value: None,
            interval_ms: None,
            expression: None,
        }
    }

    /// 便捷构造 time_based 周期条件。
    pub fn periodic(interval_ms: u64) -> Self {
        Self {
            entity: None,
            field: None,
            operator: None,
            value: None,
            interval_ms: Some(interval_ms),
            expression: None,
        }
    }

    fn key(&self) -> Option<String> {
        match (&self.entity, &self.field) {
            (Some(e), Some(f)) => Some(format!("{e}.{f}")),
            _ => None,
        }
    }
}

fn default_enabled() -> bool {
    true
}

/// 协议 `ReasonTrigger` / `SelfDrivingTrigger` 的统一 Rust 表示。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasonTrigger {
    pub trigger_id: String,
    pub kind: TriggerKind,
    pub condition: TriggerCondition,
    pub action: TriggerAction,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl ReasonTrigger {
    pub fn new(
        trigger_id: &str,
        kind: TriggerKind,
        condition: TriggerCondition,
        action: TriggerAction,
    ) -> Self {
        Self {
            trigger_id: trigger_id.to_string(),
            kind,
            condition,
            action,
            enabled: true,
        }
    }

    /// 对当前世界快照求值。返回 true 表示该 trigger 命中、应触发其 action。
    ///
    /// 求值顺序：disabled → false；time_based（`interval_ms`）→ 距上次 fire 是否超过 interval；
    /// field-based → 取 `entity.field` 当前值按算子比较；`expression`-only → WP1 不执行，恒 false。
    pub fn evaluate(&self, ctx: &ReasonContext) -> bool {
        if !self.enabled {
            return false;
        }

        // 1. time_based 优先。
        if let Some(interval) = self.condition.interval_ms {
            let last = ctx.last_fired_ms.get(&self.trigger_id).copied().unwrap_or(0);
            return ctx.now_ms.saturating_sub(last) >= interval;
        }

        // 2. field-based。
        if let (Some(key), Some(op)) = (self.condition.key(), self.condition.operator) {
            let current = ctx.current.get(&key);
            return match op {
                CompareOp::Changed => ctx.previous.get(&key) != current,
                CompareOp::Equals => current == self.condition.value.as_ref(),
                CompareOp::NotEquals => current != self.condition.value.as_ref(),
                CompareOp::GreaterThan => compare_numeric(current, self.condition.value.as_ref())
                    .map(|ord| ord.is_gt())
                    .unwrap_or(false),
                CompareOp::LessThan => compare_numeric(current, self.condition.value.as_ref())
                    .map(|ord| ord.is_lt())
                    .unwrap_or(false),
                CompareOp::Contains => value_contains(current, self.condition.value.as_ref()),
            };
        }

        // 3. expression-only：WP1 不执行任意表达式（安全），恒 false。
        false
    }
}

/// 数值比较：双方都能解析成 f64 才比较，否则 None（视为不满足）。
fn compare_numeric(
    a: Option<&serde_json::Value>,
    b: Option<&serde_json::Value>,
) -> Option<std::cmp::Ordering> {
    let av = a?.as_f64()?;
    let bv = b?.as_f64()?;
    av.partial_cmp(&bv)
}

/// Contains：current 是字符串 → 子串包含；current 是数组 → 元素包含。
fn value_contains(current: Option<&serde_json::Value>, needle: Option<&serde_json::Value>) -> bool {
    let (Some(current), Some(needle)) = (current, needle) else {
        return false;
    };
    match current {
        serde_json::Value::String(s) => needle.as_str().map(|n| s.contains(n)).unwrap_or(false),
        serde_json::Value::Array(arr) => arr.contains(needle),
        _ => false,
    }
}

/// REASONING↔WAITING 求值上下文：agent 当前感知到的世界快照（注入，不在求值里取系统时钟）。
#[derive(Debug, Clone, Default)]
pub struct ReasonContext {
    /// "entity.field" -> 当前值。
    pub current: HashMap<String, serde_json::Value>,
    /// "entity.field" -> 上一轮值（供 `Changed` 算子）。
    pub previous: HashMap<String, serde_json::Value>,
    /// 当前时间（epoch 毫秒），由调用方注入。
    pub now_ms: u64,
    /// trigger_id -> 上次 fire 的 now_ms（time_based 用）。
    pub last_fired_ms: HashMap<String, u64>,
}

impl ReasonContext {
    pub fn new(now_ms: u64) -> Self {
        Self {
            now_ms,
            ..Default::default()
        }
    }

    /// 设置某 entity.field 的当前值（链式）。
    pub fn with_current(mut self, entity: &str, field: &str, value: serde_json::Value) -> Self {
        self.current.insert(format!("{entity}.{field}"), value);
        self
    }

    /// 设置某 entity.field 的上一轮值（链式）。
    pub fn with_previous(mut self, entity: &str, field: &str, value: serde_json::Value) -> Self {
        self.previous.insert(format!("{entity}.{field}"), value);
        self
    }
}

/// REASONING↔WAITING 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningState {
    /// 等待外部输入/条件，持续感知世界。
    Waiting,
    /// 自主推理：分析状态与目标、决定是否调 LLM、生成/选择计划。
    Reasoning,
}

/// 一次 tick 命中的 trigger。
#[derive(Debug, Clone, PartialEq)]
pub struct FiredTrigger {
    pub trigger_id: String,
    pub kind: TriggerKind,
    pub action: TriggerAction,
}

/// 自主驱动引擎：持有 trigger 注册表与 REASONING↔WAITING 状态。
///
/// 用法（WP7 接 daemon 时）：每个 WAITING tick 调 [`SelfDriveEngine::tick`] 传入世界快照；
/// 若返回非空且含 `StartReasoning`，引擎转 REASONING，调用方据 fired trigger 驱动推理；
/// 推理完成调 [`SelfDriveEngine::complete_reasoning`] 回 WAITING。
#[derive(Debug, Default)]
pub struct SelfDriveEngine {
    triggers: Vec<ReasonTrigger>,
    state: ReasoningState,
    last_fired_ms: HashMap<String, u64>,
}

impl Default for ReasoningState {
    fn default() -> Self {
        ReasoningState::Waiting
    }
}

impl SelfDriveEngine {
    pub fn new() -> Self {
        Self {
            triggers: Vec::new(),
            state: ReasoningState::Waiting,
            last_fired_ms: HashMap::new(),
        }
    }

    pub fn register(&mut self, trigger: ReasonTrigger) {
        self.triggers.push(trigger);
    }

    /// 替换整个触发集（用于热刷新 schedule store），但**保留** `last_fired_ms`（按 trigger_id），
    /// 这样 periodic trigger 的计时不会因刷新被重置（已消失 trigger 的残留 last_fired 无害）。
    pub fn set_triggers(&mut self, triggers: Vec<ReasonTrigger>) {
        self.triggers = triggers;
    }

    pub fn state(&self) -> ReasoningState {
        self.state
    }

    pub fn triggers(&self) -> &[ReasonTrigger] {
        &self.triggers
    }

    /// WAITING tick：用引擎内部 `last_fired_ms` 覆盖 ctx 后评估全部 trigger。
    /// 命中的 trigger 记录 fire 时间；若有 `StartReasoning` 动作则状态转 REASONING。
    /// 返回全部命中 trigger（调用方据 action 分别处理 notify / execute_plan / start_reasoning）。
    pub fn tick(&mut self, ctx: &ReasonContext) -> Vec<FiredTrigger> {
        // 用引擎权威的 last_fired_ms 求值（ctx 自带的仅作 fallback）。
        let mut eval_ctx = ctx.clone();
        for (k, v) in &self.last_fired_ms {
            eval_ctx.last_fired_ms.insert(k.clone(), *v);
        }

        let mut fired = Vec::new();
        for trigger in &self.triggers {
            if trigger.evaluate(&eval_ctx) {
                fired.push(FiredTrigger {
                    trigger_id: trigger.trigger_id.clone(),
                    kind: trigger.kind,
                    action: trigger.action,
                });
            }
        }

        for f in &fired {
            self.last_fired_ms.insert(f.trigger_id.clone(), ctx.now_ms);
        }
        if fired.iter().any(|f| f.action == TriggerAction::StartReasoning) {
            self.state = ReasoningState::Reasoning;
        }
        fired
    }

    /// REASONING 完成 → 回 WAITING。
    pub fn complete_reasoning(&mut self) {
        self.state = ReasoningState::Waiting;
    }
}

// ===== WP4：REASONING 的 StateOp 规划 + agent 自主采纳 =====
// 协议铁律（Bridge_Protocol_V3.2.md §6.1）：LLM 只输出 StateOp[] 建议，
// **agent 自主决定是否采纳/执行**。本段把"LLM 规划"抽象成可 mock 的 trait，
// 把"采纳决策"做成 agent 拥有的确定性逻辑（不依赖 LLM、可单测）。

/// StateOp 类型（协议 `StateOpType`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateOpType {
    Read,
    Create,
    Update,
    Delete,
    Query,
}

/// 风险等级（供 WP5 L5 DecisionRequest 高风险门判定）。
/// D-12：derive `PartialOrd`/`Ord` 让 `risk_budget` 可比较（Low < Medium < High）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// 状态补丁（协议 `StatePatch`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StatePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<HashMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unset: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub increment: Option<HashMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<HashMap<String, Vec<serde_json::Value>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<HashMap<String, Vec<serde_json::Value>>>,
}

impl StatePatch {
    /// 该补丁触及的所有字段名（set/unset/increment/push/pull 的 key）。供 forbidden_fields 校验。
    fn touched_fields(&self) -> Vec<String> {
        let mut fields = Vec::new();
        if let Some(m) = &self.set {
            fields.extend(m.keys().cloned());
        }
        if let Some(v) = &self.unset {
            fields.extend(v.iter().cloned());
        }
        if let Some(m) = &self.increment {
            fields.extend(m.keys().cloned());
        }
        if let Some(m) = &self.push {
            fields.extend(m.keys().cloned());
        }
        if let Some(m) = &self.pull {
            fields.extend(m.keys().cloned());
        }
        fields
    }
}

/// 单条状态操作（协议 `StateOp` 的聚焦子集）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateOp {
    pub op_id: String,
    #[serde(rename = "type")]
    pub op_type: StateOpType,
    /// 目标实体 id 或实体类型。
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<StatePatch>,
}

impl StateOp {
    pub fn new(op_id: &str, op_type: StateOpType, target: &str) -> Self {
        Self {
            op_id: op_id.to_string(),
            op_type,
            target: target.to_string(),
            patch: None,
        }
    }

    pub fn with_patch(mut self, patch: StatePatch) -> Self {
        self.patch = Some(patch);
        self
    }

    /// 风险等级启发：delete=High（不可逆），create/update=Medium（改状态），read/query=Low。
    /// WP5 再叠加 target/field 维度（资金/权限）的细化。
    pub fn risk_level(&self) -> RiskLevel {
        match self.op_type {
            StateOpType::Delete => RiskLevel::High,
            StateOpType::Create | StateOpType::Update => RiskLevel::Medium,
            StateOpType::Read | StateOpType::Query => RiskLevel::Low,
        }
    }

    fn touched_fields(&self) -> Vec<String> {
        self.patch.as_ref().map(|p| p.touched_fields()).unwrap_or_default()
    }
}

/// 规划约束（协议 `LLMInput.constraints`）——agent 据此约束并校验 LLM 建议。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanConstraints {
    pub max_ops: usize,
    /// 允许的 op 类型；None=全允许。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_ops: Option<Vec<StateOpType>>,
    /// 禁止触及的字段（任一 patch 触及即拒该 op）。
    #[serde(default)]
    pub forbidden_fields: Vec<String>,
    /// D-12：风险预算——`op.risk_level() >= risk_budget` 的 op 需 L5 审查（不自动执行）。
    /// 默认 `High`（仅高风险需审查·与旧行为一致）；`HighFailureRate` 异常时降到 `Medium`
    /// （中高风险都需审查·收紧自主权）。语义：值越低 = 风险容忍度越低 = 更多 op 需审查。
    #[serde(default = "default_risk_budget")]
    pub risk_budget: RiskLevel,
    /// D-12：若 true·所有 op 都需 L5 审查（不自动执行）。`HighFailureRate` 严重时注入。
    #[serde(default)]
    pub require_l5_review: bool,
    /// D-12：被封锁的 step/op id（`RecurringFailure` 注入）·`decide_adoption` 匹配 `op_id` 即拒。
    #[serde(default)]
    pub blocked_steps: Vec<String>,
}

fn default_risk_budget() -> RiskLevel {
    RiskLevel::High
}

impl Default for PlanConstraints {
    fn default() -> Self {
        Self {
            max_ops: 16,
            allowed_ops: None,
            forbidden_fields: Vec::new(),
            risk_budget: RiskLevel::High,
            require_l5_review: false,
            blocked_steps: Vec::new(),
        }
    }
}

/// LLM 规划建议（协议 `LLMOutput` 聚焦子集）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmPlan {
    pub ops: Vec<StateOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// LLM 规划器抽象：据目标 + 世界快照 + 约束产出 StateOp[] 建议。
/// 真实现（WP4b）包 `agent-model-gateway`；测试用 mock。**只产建议，不执行**。
pub trait StatePlanner {
    async fn plan(
        &self,
        goal: &str,
        ctx: &ReasonContext,
        constraints: &PlanConstraints,
    ) -> Result<LlmPlan, String>;
}

/// 单条 op 被拒原因。
#[derive(Debug, Clone, PartialEq)]
pub struct RejectedOp {
    pub op: StateOp,
    pub reason: String,
}

/// agent 自主采纳决策结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ReasoningOutcome {
    /// 采纳、可执行的 op。
    pub adopted: Vec<StateOp>,
    /// 拒绝的 op + 原因。
    pub rejected: Vec<RejectedOp>,
    /// 采纳项里需要 L5 人类决策（高风险）的 op_id（WP5 据此发 DecisionRequest）。
    pub needs_decision: Vec<String>,
    pub note: String,
}

/// agent 自主采纳逻辑（确定性、不依赖 LLM、可被执行管线复用）：
/// 逐条校验 LLM 建议的 op——超 max_ops、op 类型不在 allowed_ops、patch 触及 forbidden_fields → 拒；
/// 其余采纳；采纳项里风险 High 标入 needs_decision（交 L5 门）。
pub fn decide_adoption(plan: &LlmPlan, constraints: &PlanConstraints) -> ReasoningOutcome {
    let mut adopted = Vec::new();
    let mut rejected = Vec::new();
    let mut needs_decision = Vec::new();

    for op in &plan.ops {
        if adopted.len() >= constraints.max_ops {
            rejected.push(RejectedOp {
                op: op.clone(),
                reason: format!("exceeds max_ops={}", constraints.max_ops),
            });
            continue;
        }
        if let Some(allowed) = &constraints.allowed_ops {
            if !allowed.contains(&op.op_type) {
                rejected.push(RejectedOp {
                    op: op.clone(),
                    reason: format!("op_type {:?} not in allowed_ops", op.op_type),
                });
                continue;
            }
        }
        let touched = op.touched_fields();
        if let Some(bad) = touched
            .iter()
            .find(|f| constraints.forbidden_fields.contains(*f))
        {
            rejected.push(RejectedOp {
                op: op.clone(),
                reason: format!("touches forbidden field '{bad}'"),
            });
            continue;
        }
        // D-12：blocked_steps 硬门——RecurringFailure 注入的 step/op id 直接拒。
        if constraints.blocked_steps.iter().any(|s| s == &op.op_id) {
            rejected.push(RejectedOp {
                op: op.clone(),
                reason: format!("op_id '{}' is in blocked_steps (recurring failure)", op.op_id),
            });
            continue;
        }
        // D-12：require_l5_review 硬门——HighFailureRate 严重时所有 op 都需 L5 审查。
        if constraints.require_l5_review {
            needs_decision.push(op.op_id.clone());
            adopted.push(op.clone());
            continue;
        }
        // D-12：risk_budget 门——risk_level >= risk_budget 的 op 需 L5 审查（默认 High·仅高风险需审查）。
        // 取代旧 `== High` 硬编码·让风险预算可调（HighFailureRate 时降到 Medium 收紧自主权）。
        if op.risk_level() >= constraints.risk_budget {
            needs_decision.push(op.op_id.clone());
        }
        adopted.push(op.clone());
    }

    let note = format!(
        "adopted {} / rejected {} / needs_decision {}",
        adopted.len(),
        rejected.len(),
        needs_decision.len()
    );
    ReasoningOutcome {
        adopted,
        rejected,
        needs_decision,
        note,
    }
}

/// REASONING 推理器：持有规划器，执行「调 LLM 拿建议 → agent 自主采纳」。
pub struct Reasoner<P: StatePlanner> {
    planner: P,
}

impl<P: StatePlanner> Reasoner<P> {
    pub fn new(planner: P) -> Self {
        Self { planner }
    }

    /// agent 自主采纳（委托给自由函数 [`decide_adoption`]，供执行管线复用）。
    pub fn decide(plan: &LlmPlan, constraints: &PlanConstraints) -> ReasoningOutcome {
        decide_adoption(plan, constraints)
    }

    /// 端到端 REASONING：调规划器拿建议 → agent 自主采纳 → 返回 outcome。
    pub async fn reason(
        &self,
        goal: &str,
        ctx: &ReasonContext,
        constraints: &PlanConstraints,
    ) -> Result<ReasoningOutcome, String> {
        let plan = self.planner.plan(goal, ctx, constraints).await?;
        Ok(Self::decide(&plan, constraints))
    }
}

// ===== WP5：L5 DecisionRequest 高风险门 =====
// 协议 §7.1：高风险操作（资金/权限/对外）需人类决策。本段把 WP4 采纳后的高风险 op
// 拦在执行前，产出 DecisionRequest（带 risk_assessment + timeout + default_action）。
// 默认 default_action=Reject（超时安全拒），即「拿不到人类决策就不执行高风险」。
// auto_approve_high_risk 反映 operator 档（operator_full 等）——对齐 conversation.rs 的 operator gate 语义。

/// 决策类型（协议 `DecisionRequest.type`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionType {
    Approval,
    Confirmation,
    Selection,
    ConflictResolution,
}

/// 超时默认动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionDefault {
    /// 超时安全拒（默认）。
    Reject,
    /// 超时放行（仅显式低风险/运营授权场景）。
    Approve,
}

/// 高风险操作的人类决策请求（协议 `DecisionRequest` 聚焦子集）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRequest {
    pub decision_id: String,
    pub op_id: String,
    #[serde(rename = "type")]
    pub decision_type: DecisionType,
    pub risk_level: RiskLevel,
    pub summary: String,
    pub timeout_ms: u64,
    pub default_action: DecisionDefault,
}

/// 经 L5 门切分后的执行计划。
#[derive(Debug, Clone, PartialEq)]
pub struct GatedExecution {
    /// 可立即执行的 op。
    pub executable: Vec<StateOp>,
    /// 等人类决策的 op + 其 DecisionRequest。
    pub pending: Vec<(StateOp, DecisionRequest)>,
}

/// L5 决策门。
#[derive(Debug, Clone)]
pub struct DecisionGate {
    /// 运营档是否对高风险 op 自动放行（operator_full 等）；默认 false=需人类决策。
    pub auto_approve_high_risk: bool,
    pub default_timeout_ms: u64,
}

impl Default for DecisionGate {
    fn default() -> Self {
        Self {
            auto_approve_high_risk: false,
            default_timeout_ms: 300_000,
        }
    }
}

impl DecisionGate {
    /// 把 REASONING 采纳的 op 经 L5 门切分：高风险且未运营放行 → 挂起 + 发 DecisionRequest；
    /// 其余可立即执行。decision_id 由 seed+op_id 确定性派生（可测、无随机/时钟依赖）。
    pub fn gate(&self, adopted: &[StateOp], decision_id_seed: &str) -> GatedExecution {
        let mut executable = Vec::new();
        let mut pending = Vec::new();
        for op in adopted {
            if op.risk_level() == RiskLevel::High && !self.auto_approve_high_risk {
                let req = DecisionRequest {
                    decision_id: format!("{decision_id_seed}-{}", op.op_id),
                    op_id: op.op_id.clone(),
                    decision_type: DecisionType::Approval,
                    risk_level: op.risk_level(),
                    summary: format!("high-risk {:?} on {}", op.op_type, op.target),
                    timeout_ms: self.default_timeout_ms,
                    default_action: DecisionDefault::Reject,
                };
                pending.push((op.clone(), req));
            } else {
                executable.push(op.clone());
            }
        }
        GatedExecution {
            executable,
            pending,
        }
    }
}

