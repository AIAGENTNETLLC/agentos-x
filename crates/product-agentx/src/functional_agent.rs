//! 职能 agent 进程模型 + 名册（B1 协调底座核心）。
//!
//! 把「一个 daemon = 一个 agent」扩成「一个 daemon = 内核/调度器 + 多个职能 agent 进程」。
//! 每个职能 agent 是名册里一个被调度单元（有 id/职能/persona/生命周期相位），
//! 同一职能可多实例（如两个客服）。
//!
//! 本模块还提供**真 intra-daemon 路由**（[`FunctionalAgentRoster::route`]）——把消息真投递到
//! 收件人的 inbox，取代旧 `AgentCommManager` 那种「自己发给自己、永不送达」的死 `Vec` 骨架。
//! 跨 daemon / 跨机的 IPC 是后续事；同一 daemon 内的多职能 agent 协作，进程内路由就是对的机制。
//!
//! 复用既有件：[`crate::agent_function::AgentFunction`]（职能类型）、
//! [`crate::persona::AgentPersona`]（人设）、[`crate::agent_comm::AgentMessage`]（消息）。

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::agent_comm::{AgentMessage, ChannelType};
use crate::agent_function::AgentFunction;
use crate::persona::AgentPersona;

/// 职能 agent 名册配置条目（`AGENTX_HOME/roster/functional_agents.json` 的一项）。
/// 最小形态：声明职能 + 可选名字（其余 persona 字段用默认）。
#[derive(Debug, Clone, Deserialize)]
pub struct FunctionalAgentSpec {
    /// 职能（认中文名/英文 code/别名·见 [`AgentFunction::from_str_ci`]）。
    pub function: String,
    /// 可选实例名字（落 persona.name·UI/日志友好）。
    #[serde(default)]
    pub name: Option<String>,
}

/// 宽松解析名册配置 JSON（数组）。解析失败返回空（缺省=空名册=零行为变化·不让坏配置崩 daemon）。
pub fn parse_roster_config(json: &str) -> Vec<FunctionalAgentSpec> {
    serde_json::from_str::<Vec<FunctionalAgentSpec>>(json).unwrap_or_default()
}

/// B6：标准职能团队的 spec（运营/财务/客服/营销/行政/招聘·一职能一实例·默认中文名）。
///
/// operator 不必手写名册 JSON：用 `"builtin-workforce"` 简写即 spawn 这套标准团队
/// （见 daemon `load_functional_roster`）。每个 agent 的角色能力包 = `capabilities_for_function`
/// （设计文档 §4.3）·persona 取默认（operator 可后续覆盖）·协作行为由各 agent LLM 自驱（运行时）。
pub fn builtin_workforce_specs() -> Vec<FunctionalAgentSpec> {
    AgentFunction::builtin_workforce()
        .into_iter()
        .map(|f| FunctionalAgentSpec {
            function: f.code(),
            name: Some(f.display_zh()),
        })
        .collect()
}

/// 职能 agent 生命周期相位（语义对齐自驱循环 REASONING↔WAITING）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionalAgentPhase {
    /// 刚建立、未进入循环。
    Spawned,
    /// 空闲自检（等待目标/计划/事件）。
    Idle,
    /// 推理中。
    Reasoning,
    /// 执行中。
    Running,
    /// 监听世界变化。
    Waiting,
    /// 已停止（不再被调度）。
    Stopped,
}

/// 一个职能 agent 实例（daemon 内被调度单元）。
#[derive(Debug, Clone)]
pub struct FunctionalAgent {
    /// 实例唯一 id（如 `finance-1`、`customer_service-2`·支持同职能多实例）。
    pub id: String,
    /// 职能类型。
    pub function: AgentFunction,
    /// 人设（喂 LLM）。
    pub persona: AgentPersona,
    /// 当前生命周期相位。
    pub phase: FunctionalAgentPhase,
    /// 建立时刻。
    pub created_at: DateTime<Utc>,
}

impl FunctionalAgent {
    /// 是否活跃（非 Stopped·可被调度/可收件）。
    pub fn is_active(&self) -> bool {
        self.phase != FunctionalAgentPhase::Stopped
    }
}

/// daemon 内的职能 agent 名册 + 进程内消息路由。
#[derive(Debug, Default)]
pub struct FunctionalAgentRoster {
    /// id → 职能 agent（BTreeMap 保证遍历/路由顺序确定·可测）。
    agents: BTreeMap<String, FunctionalAgent>,
    /// id → 待收消息队列（真投递落点）。
    inbox: HashMap<String, Vec<AgentMessage>>,
    /// 职能码 → 下一个实例序号（生成多实例 id）。
    seq: HashMap<String, u32>,
}

impl FunctionalAgentRoster {
    pub fn new() -> Self {
        Self::default()
    }

    /// 起一个职能 agent，返回其实例 id（同职能自动递增序号→多实例）。
    pub fn spawn(&mut self, function: AgentFunction, persona: AgentPersona) -> String {
        // id 前缀用职能码，自定义职能的 `custom:xxx` 冒号换下划线保证 id 安全。
        let prefix = function.code().replace(':', "_");
        let n = self.seq.entry(prefix.clone()).or_insert(0);
        *n += 1;
        let id = format!("{}-{}", prefix, *n);
        let agent = FunctionalAgent {
            id: id.clone(),
            function,
            persona,
            phase: FunctionalAgentPhase::Spawned,
            created_at: Utc::now(),
        };
        self.agents.insert(id.clone(), agent);
        self.inbox.insert(id.clone(), Vec::new());
        id
    }

    pub fn get(&self, id: &str) -> Option<&FunctionalAgent> {
        self.agents.get(id)
    }

    /// 当前全部职能 agent（确定顺序）。
    pub fn list(&self) -> Vec<&FunctionalAgent> {
        self.agents.values().collect()
    }

    /// 活跃 agent 数。
    pub fn active_count(&self) -> usize {
        self.agents.values().filter(|a| a.is_active()).count()
    }

    /// 按职能查活跃实例（Forge 主动调度按职能路由任务的依据）。
    pub fn by_function(&self, function: &AgentFunction) -> Vec<&FunctionalAgent> {
        self.agents
            .values()
            .filter(|a| a.is_active() && &a.function == function)
            .collect()
    }

    /// 切换某 agent 的生命周期相位。返回是否命中。
    pub fn set_phase(&mut self, id: &str, phase: FunctionalAgentPhase) -> bool {
        match self.agents.get_mut(id) {
            Some(a) => {
                a.phase = phase;
                true
            }
            None => false,
        }
    }

    /// 停止某 agent（标 Stopped·不再被调度/收件，inbox 清空）。返回是否命中。
    pub fn stop(&mut self, id: &str) -> bool {
        if let Some(a) = self.agents.get_mut(id) {
            a.phase = FunctionalAgentPhase::Stopped;
            self.inbox.remove(id);
            true
        } else {
            false
        }
    }

    /// **真路由**：按消息通道把 `msg` 投到收件人 inbox，返回真送达的份数。
    /// - Direct → 唯一 recipient（活跃且存在才送）。
    /// - Broadcast → 除发送者外全部活跃 agent。
    /// - Topic/Fleet/Organization → 当前按广播语义投给除发送者外全部活跃 agent（订阅过滤后续细化）。
    pub fn route(&mut self, msg: AgentMessage) -> usize {
        match msg.channel {
            ChannelType::Direct => {
                let Some(rcpt) = msg.recipient_agin.clone() else {
                    return 0;
                };
                let active = self
                    .agents
                    .get(&rcpt)
                    .map(|a| a.is_active())
                    .unwrap_or(false);
                if active {
                    let mut m = msg;
                    m.mark_delivered();
                    self.inbox.entry(rcpt).or_default().push(m);
                    1
                } else {
                    0
                }
            }
            ChannelType::Broadcast
            | ChannelType::Topic
            | ChannelType::Fleet
            | ChannelType::Organization => {
                let recipients: Vec<String> = self
                    .agents
                    .values()
                    .filter(|a| a.is_active() && a.id != msg.sender_agin)
                    .map(|a| a.id.clone())
                    .collect();
                let mut delivered = 0;
                for rcpt in recipients {
                    let mut m = msg.clone();
                    m.recipient_agin = Some(rcpt.clone());
                    m.mark_delivered();
                    self.inbox.entry(rcpt).or_default().push(m);
                    delivered += 1;
                }
                delivered
            }
        }
    }

    /// 取走某 agent 的全部待收消息（取走即清空）。
    pub fn drain_inbox(&mut self, id: &str) -> Vec<AgentMessage> {
        self.inbox
            .get_mut(id)
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// 某 agent 当前待收消息数（不取走）。
    pub fn inbox_len(&self, id: &str) -> usize {
        self.inbox.get(id).map(|v| v.len()).unwrap_or(0)
    }

    /// 主动调度：把一条任务派给指定职能的某活跃实例（多实例时选 inbox 最少的=最闲的·负载均衡）。
    /// 返回被选中的 agent id；该职能无活跃实例时返回 `None`（调用方可据此动态起一个再派）。
    /// 这是 Forge 主动调度器「按职能路由任务 → 职能 agent」的进程内核心原语。
    pub fn dispatch_to_function(
        &mut self,
        function: &AgentFunction,
        sender: &str,
        payload: &str,
    ) -> Option<String> {
        let chosen = self
            .agents
            .values()
            .filter(|a| a.is_active() && &a.function == function)
            .min_by_key(|a| self.inbox.get(&a.id).map(|v| v.len()).unwrap_or(0))
            .map(|a| a.id.clone())?;
        self.route(AgentMessage::new_direct(sender, &chosen, payload));
        Some(chosen)
    }

    /// 按配置批量起职能 agent，返回成功起的数量。配置驱动 daemon 启动时建团队。
    pub fn spawn_from_specs(&mut self, specs: &[FunctionalAgentSpec]) -> usize {
        let mut n = 0;
        for spec in specs {
            let function = AgentFunction::from_str_ci(&spec.function);
            let mut persona = AgentPersona::default();
            if let Some(name) = &spec.name {
                if !name.trim().is_empty() {
                    persona.name = name.trim().to_string();
                }
            }
            // persona.role 落职能中文名（喂 LLM 自我认知·与强类型 function 一致）。
            persona.role = function.display_zh();
            self.spawn(function, persona);
            n += 1;
        }
        n
    }

    /// 推进名册一拍：取走每个活跃 agent 的待收消息（最小「处理一步」·返回本拍处理的消息总数）。
    /// 当前是消费 inbox 的占位步（真自驱 LLM 循环 per-agent 是后续片）；空名册=0=no-op。
    pub fn tick(&mut self) -> usize {
        let active_ids: Vec<String> = self
            .agents
            .values()
            .filter(|a| a.is_active())
            .map(|a| a.id.clone())
            .collect();
        let mut processed = 0;
        for id in active_ids {
            processed += self.drain_inbox(&id).len();
        }
        processed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn persona(name: &str) -> AgentPersona {
        let mut p = AgentPersona::default();
        p.name = name.to_string();
        p
    }

    #[test]
    fn spawn_supports_multi_instance_same_function() {
        let mut r = FunctionalAgentRoster::new();
        let cs1 = r.spawn(AgentFunction::CustomerService, persona("客服A"));
        let cs2 = r.spawn(AgentFunction::CustomerService, persona("客服B"));
        let fin = r.spawn(AgentFunction::Finance, persona("财务"));
        assert_eq!(cs1, "customer_service-1");
        assert_eq!(cs2, "customer_service-2");
        assert_eq!(fin, "finance-1");
        assert_eq!(r.active_count(), 3);
        assert_eq!(r.by_function(&AgentFunction::CustomerService).len(), 2);
        assert_eq!(r.by_function(&AgentFunction::Finance).len(), 1);
    }

    #[test]
    fn direct_route_delivers_only_to_recipient() {
        let mut r = FunctionalAgentRoster::new();
        let fin = r.spawn(AgentFunction::Finance, persona("财务"));
        let cs1 = r.spawn(AgentFunction::CustomerService, persona("客服A"));
        let cs2 = r.spawn(AgentFunction::CustomerService, persona("客服B"));
        let n = r.route(AgentMessage::new_direct(&fin, &cs1, "对账请示"));
        assert_eq!(n, 1);
        assert_eq!(r.inbox_len(&cs1), 1);
        assert_eq!(r.inbox_len(&cs2), 0);
        let got = r.drain_inbox(&cs1);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].payload, "对账请示");
        // 取走即清空
        assert_eq!(r.inbox_len(&cs1), 0);
    }

    #[test]
    fn broadcast_reaches_all_except_sender() {
        let mut r = FunctionalAgentRoster::new();
        let ops = r.spawn(AgentFunction::Operations, persona("运营"));
        let _fin = r.spawn(AgentFunction::Finance, persona("财务"));
        let _cs = r.spawn(AgentFunction::CustomerService, persona("客服"));
        let n = r.route(AgentMessage::new_broadcast(&ops, "本周冲刺目标"));
        assert_eq!(n, 2); // 财务 + 客服·不含发送者运营
        assert_eq!(r.inbox_len(&ops), 0);
    }

    #[test]
    fn direct_to_stopped_agent_not_delivered() {
        let mut r = FunctionalAgentRoster::new();
        let fin = r.spawn(AgentFunction::Finance, persona("财务"));
        let cs = r.spawn(AgentFunction::CustomerService, persona("客服"));
        assert!(r.stop(&cs));
        assert_eq!(r.active_count(), 1);
        let n = r.route(AgentMessage::new_direct(&fin, &cs, "hi"));
        assert_eq!(n, 0);
        assert_eq!(r.by_function(&AgentFunction::CustomerService).len(), 0);
    }

    #[test]
    fn dispatch_picks_least_loaded_instance() {
        let mut r = FunctionalAgentRoster::new();
        let cs1 = r.spawn(AgentFunction::CustomerService, persona("客服A"));
        let cs2 = r.spawn(AgentFunction::CustomerService, persona("客服B"));
        // 先给 cs1 塞一条 → cs1 更忙
        r.route(AgentMessage::new_direct("sys", &cs1, "preload"));
        let chosen = r
            .dispatch_to_function(&AgentFunction::CustomerService, "forge", "新工单")
            .unwrap();
        assert_eq!(chosen, cs2); // 选更闲的 cs2
        assert_eq!(r.inbox_len(&cs2), 1);
        // 无该职能活跃实例 → None
        assert!(r
            .dispatch_to_function(&AgentFunction::Finance, "forge", "x")
            .is_none());
    }

    #[test]
    fn config_drives_roster_build() {
        let json = r#"[
            {"function": "客服", "name": "客服小美"},
            {"function": "finance"},
            {"function": "客服"}
        ]"#;
        let specs = parse_roster_config(json);
        assert_eq!(specs.len(), 3);
        let mut r = FunctionalAgentRoster::new();
        assert_eq!(r.spawn_from_specs(&specs), 3);
        assert_eq!(r.active_count(), 3);
        assert_eq!(r.by_function(&AgentFunction::CustomerService).len(), 2);
        // persona 落了名字 + 职能中文角色
        let cs1 = r.get("customer_service-1").unwrap();
        assert_eq!(cs1.persona.name, "客服小美");
        assert_eq!(cs1.persona.role, "客服");
    }

    #[test]
    fn bad_config_yields_empty_no_crash() {
        assert!(parse_roster_config("not json").is_empty());
        assert!(parse_roster_config("{}").is_empty());
        assert!(parse_roster_config("").is_empty());
    }

    #[test]
    fn tick_drains_active_inboxes() {
        let mut r = FunctionalAgentRoster::new();
        assert_eq!(r.tick(), 0); // 空名册 no-op
        let fin = r.spawn(AgentFunction::Finance, persona("财务"));
        let cs = r.spawn(AgentFunction::CustomerService, persona("客服"));
        r.route(AgentMessage::new_direct(&fin, &cs, "工单1"));
        r.route(AgentMessage::new_direct(&fin, &cs, "工单2"));
        assert_eq!(r.tick(), 2); // 处理了客服 inbox 的 2 条
        assert_eq!(r.inbox_len(&cs), 0);
        assert_eq!(r.tick(), 0); // 再 tick 无待收
    }

    #[test]
    fn phase_transitions() {
        let mut r = FunctionalAgentRoster::new();
        let id = r.spawn(AgentFunction::Marketing, persona("营销"));
        assert_eq!(r.get(&id).unwrap().phase, FunctionalAgentPhase::Spawned);
        assert!(r.set_phase(&id, FunctionalAgentPhase::Reasoning));
        assert_eq!(r.get(&id).unwrap().phase, FunctionalAgentPhase::Reasoning);
        assert!(!r.set_phase("nope-1", FunctionalAgentPhase::Idle));
    }

    #[test]
    fn builtin_workforce_specs_define_six_functions() {
        let specs = builtin_workforce_specs();
        assert_eq!(specs.len(), 6, "标准团队=六职能");
        // spawn 出来覆盖运营/财务/客服/营销/行政/招聘全部六职能·各一实例。
        let mut r = FunctionalAgentRoster::new();
        assert_eq!(r.spawn_from_specs(&specs), 6);
        for f in AgentFunction::builtin_workforce() {
            assert_eq!(r.by_function(&f).len(), 1, "{:?} 应有一个实例", f);
        }
        // persona.role 落职能中文名（喂 LLM 自我认知）。
        let finance = &r.by_function(&AgentFunction::Finance)[0];
        assert_eq!(finance.persona.role, AgentFunction::Finance.display_zh());
    }
}
