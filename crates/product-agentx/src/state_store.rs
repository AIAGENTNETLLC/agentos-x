//! WP7b：agent 自有本地实体存储 + StateOp 执行器 + REASONING→执行管线。
//!
//! 第一性：协议 StateOp 是对「实体存储」的状态变更，但 daemon 没有通用状态层。这里建一个
//! **agent 自己拥有的本地实体存储**（JSON doc store，`storage/state/entities.json`），StateOp 在它
//! 上面执行。这是 agent 的自有工作状态（goals/facts/进度），安全——不碰 OS/文件/服务（那些仍在
//! 高危工具门后）。闭环：agent 在自己的 state 上 reason→plan→执行回 state。
//!
//! 安全分层不变：LLM 只产建议 → `decide_adoption` 过滤越权/超限 → `DecisionGate` 把高风险挂起
//! （只执行 `executable`，`pending` 等人类决策、绝不自动执行）。

use crate::self_drive::{
    decide_adoption, DecisionGate, DecisionRequest, PlanConstraints, ReasonContext, StateOp,
    StateOpType, StatePatch, StatePlanner,
};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;

const VERSION_FIELD: &str = "_version";

/// 单条 StateOp 的执行结果（写进 receipt）。
#[derive(Debug, Clone, Serialize)]
pub struct StateOpOutcome {
    pub op_id: String,
    #[serde(rename = "type")]
    pub op_type: StateOpType,
    pub target: String,
    pub applied: bool,
    pub detail: serde_json::Value,
}

/// 一次 REASONING→执行 cycle 的报告。
#[derive(Debug, Clone, Serialize)]
pub struct CycleReport {
    pub goal: String,
    pub planned: usize,
    pub executed: Vec<StateOpOutcome>,
    pub pending_decisions: Vec<DecisionRequest>,
    pub rejected: Vec<String>,
}

/// agent 自有实体存储：`target -> { _version, ...fields }`，JSON 落盘。
pub struct StateStore {
    path: PathBuf,
    entities: serde_json::Map<String, serde_json::Value>,
}

impl StateStore {
    /// 打开 `dir/state/entities.json`（不存在则空）。
    pub fn open(storage_dir: PathBuf) -> Self {
        let path = storage_dir.join("state").join("entities.json");
        let entities = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| match v {
                serde_json::Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        Self { path, entities }
    }

    fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let serialized =
            serde_json::to_string_pretty(&serde_json::Value::Object(self.entities.clone()))
                .map_err(|e| e.to_string())?;
        std::fs::write(&self.path, serialized.as_bytes()).map_err(|e| e.to_string())
    }

    /// 扁平快照 `"target.field" -> value`（跳过 `_version`），供 [`ReasonContext::current`]。
    pub fn snapshot_flat(&self) -> HashMap<String, serde_json::Value> {
        let mut out = HashMap::new();
        for (target, doc) in &self.entities {
            if let Some(obj) = doc.as_object() {
                for (field, value) in obj {
                    if field == VERSION_FIELD {
                        continue;
                    }
                    out.insert(format!("{target}.{field}"), value.clone());
                }
            }
        }
        out
    }

    fn version_of(doc: &serde_json::Value) -> u64 {
        doc.get(VERSION_FIELD).and_then(|v| v.as_u64()).unwrap_or(0)
    }

    /// 把 StatePatch 应用到一个 doc 对象（set/unset/increment/push/pull）。
    fn apply_patch(doc: &mut serde_json::Map<String, serde_json::Value>, patch: &StatePatch) {
        if let Some(set) = &patch.set {
            for (k, v) in set {
                doc.insert(k.clone(), v.clone());
            }
        }
        if let Some(unset) = &patch.unset {
            for k in unset {
                doc.remove(k);
            }
        }
        if let Some(inc) = &patch.increment {
            for (k, delta) in inc {
                let cur = doc.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                doc.insert(
                    k.clone(),
                    serde_json::json!(cur + *delta),
                );
            }
        }
        if let Some(push) = &patch.push {
            for (k, items) in push {
                let arr = doc
                    .entry(k.clone())
                    .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                if let Some(a) = arr.as_array_mut() {
                    a.extend(items.iter().cloned());
                }
            }
        }
        if let Some(pull) = &patch.pull {
            for (k, items) in pull {
                if let Some(a) = doc.get_mut(k).and_then(|v| v.as_array_mut()) {
                    a.retain(|x| !items.contains(x));
                }
            }
        }
    }

    /// 执行单条 StateOp，mutate 后落盘。read/query 不 mutate。
    pub fn apply(&mut self, op: &StateOp) -> StateOpOutcome {
        let mk = |applied: bool, detail: serde_json::Value| StateOpOutcome {
            op_id: op.op_id.clone(),
            op_type: op.op_type,
            target: op.target.clone(),
            applied,
            detail,
        };
        match op.op_type {
            StateOpType::Read => {
                let doc = self.entities.get(&op.target).cloned();
                mk(false, serde_json::json!({ "doc": doc }))
            }
            StateOpType::Query => {
                let matches: Vec<serde_json::Value> = self
                    .entities
                    .iter()
                    .filter(|(k, _)| k.starts_with(&op.target))
                    .map(|(k, v)| serde_json::json!({ "target": k, "doc": v }))
                    .collect();
                mk(false, serde_json::json!({ "matches": matches }))
            }
            StateOpType::Create => {
                if self.entities.contains_key(&op.target) {
                    return mk(false, serde_json::json!({ "error": "already exists" }));
                }
                let mut doc = serde_json::Map::new();
                if let Some(patch) = &op.patch {
                    Self::apply_patch(&mut doc, patch);
                }
                doc.insert(VERSION_FIELD.to_string(), serde_json::json!(1));
                self.entities
                    .insert(op.target.clone(), serde_json::Value::Object(doc));
                match self.save() {
                    Ok(()) => mk(true, serde_json::json!({ "version": 1 })),
                    Err(e) => mk(false, serde_json::json!({ "error": e })),
                }
            }
            StateOpType::Update => {
                let Some(existing) = self.entities.get(&op.target).cloned() else {
                    return mk(false, serde_json::json!({ "error": "not found" }));
                };
                let mut doc = match existing {
                    serde_json::Value::Object(m) => m,
                    _ => serde_json::Map::new(),
                };
                let next_version = Self::version_of(&serde_json::Value::Object(doc.clone())) + 1;
                if let Some(patch) = &op.patch {
                    Self::apply_patch(&mut doc, patch);
                }
                doc.insert(VERSION_FIELD.to_string(), serde_json::json!(next_version));
                self.entities
                    .insert(op.target.clone(), serde_json::Value::Object(doc));
                match self.save() {
                    Ok(()) => mk(true, serde_json::json!({ "version": next_version })),
                    Err(e) => mk(false, serde_json::json!({ "error": e })),
                }
            }
            StateOpType::Delete => {
                let existed = self.entities.remove(&op.target).is_some();
                if existed {
                    match self.save() {
                        Ok(()) => mk(true, serde_json::json!({ "deleted": true })),
                        Err(e) => mk(false, serde_json::json!({ "error": e })),
                    }
                } else {
                    mk(false, serde_json::json!({ "error": "not found" }))
                }
            }
        }
    }
}

/// 端到端：在 agent 自有状态上跑一次 REASONING→执行。
/// reason（planner 只产建议）→ `decide_adoption`（agent 自主采纳）→ `DecisionGate`（高风险挂起）
/// → 只执行 `executable` 到 StateStore；`pending` 仅记录 DecisionRequest、**绝不自动执行**。
pub async fn run_reasoning_cycle<P: StatePlanner>(
    planner: &P,
    store: &mut StateStore,
    gate: &DecisionGate,
    goal: &str,
    constraints: &PlanConstraints,
    now_ms: u64,
) -> Result<CycleReport, String> {
    let mut ctx = ReasonContext::new(now_ms);
    ctx.current = store.snapshot_flat();
    let plan = planner.plan(goal, &ctx, constraints).await?;
    let planned = plan.ops.len();
    let outcome = decide_adoption(&plan, constraints);
    let gated = gate.gate(&outcome.adopted, &format!("dec-{now_ms}"));

    let mut executed = Vec::new();
    for op in &gated.executable {
        executed.push(store.apply(op));
    }
    Ok(CycleReport {
        goal: goal.to_string(),
        planned,
        executed,
        pending_decisions: gated.pending.into_iter().map(|(_, req)| req).collect(),
        rejected: outcome.rejected.into_iter().map(|r| r.reason).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::self_drive::{LlmPlan, StateOpType};
    use serde_json::json;

    fn op(id: &str, t: StateOpType, target: &str, patch: Option<StatePatch>) -> StateOp {
        let mut o = StateOp::new(id, t, target);
        o.patch = patch;
        o
    }

    fn store() -> (StateStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (StateStore::open(dir.path().to_path_buf()), dir)
    }

    #[test]
    fn create_then_read_roundtrip() {
        let (mut s, _d) = store();
        let mut set = HashMap::new();
        set.insert("status".to_string(), json!("active"));
        let patch = StatePatch {
            set: Some(set),
            ..Default::default()
        };
        let out = s.apply(&op("o1", StateOpType::Create, "goal#1", Some(patch)));
        assert!(out.applied);
        assert_eq!(out.detail["version"].as_u64(), Some(1));
        // snapshot 反映字段。
        let snap = s.snapshot_flat();
        assert_eq!(snap.get("goal#1.status"), Some(&json!("active")));
        // read 不 mutate。
        let r = s.apply(&op("o2", StateOpType::Read, "goal#1", None));
        assert!(!r.applied);
        assert_eq!(r.detail["doc"]["status"].as_str(), Some("active"));
    }

    #[test]
    fn create_rejects_duplicate() {
        let (mut s, _d) = store();
        assert!(s.apply(&op("o1", StateOpType::Create, "x", None)).applied);
        let dup = s.apply(&op("o2", StateOpType::Create, "x", None));
        assert!(!dup.applied);
        assert_eq!(dup.detail["error"].as_str(), Some("already exists"));
    }

    #[test]
    fn update_applies_patch_and_bumps_version() {
        let (mut s, _d) = store();
        let mut set = HashMap::new();
        set.insert("count".to_string(), json!(1));
        s.apply(&op(
            "c",
            StateOpType::Create,
            "e1",
            Some(StatePatch {
                set: Some(set),
                ..Default::default()
            }),
        ));
        let mut inc = HashMap::new();
        inc.insert("count".to_string(), 5.0);
        let out = s.apply(&op(
            "u",
            StateOpType::Update,
            "e1",
            Some(StatePatch {
                increment: Some(inc),
                ..Default::default()
            }),
        ));
        assert!(out.applied);
        assert_eq!(out.detail["version"].as_u64(), Some(2));
        assert_eq!(s.snapshot_flat().get("e1.count"), Some(&json!(6.0)));
    }

    #[test]
    fn update_missing_fails() {
        let (mut s, _d) = store();
        let out = s.apply(&op("u", StateOpType::Update, "nope", None));
        assert!(!out.applied);
        assert_eq!(out.detail["error"].as_str(), Some("not found"));
    }

    #[test]
    fn delete_removes_entity() {
        let (mut s, _d) = store();
        s.apply(&op("c", StateOpType::Create, "e", None));
        let out = s.apply(&op("d", StateOpType::Delete, "e", None));
        assert!(out.applied);
        assert!(s.snapshot_flat().is_empty());
    }

    #[test]
    fn persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut s = StateStore::open(dir.path().to_path_buf());
            let mut set = HashMap::new();
            set.insert("v".to_string(), json!(42));
            s.apply(&op(
                "c",
                StateOpType::Create,
                "k",
                Some(StatePatch {
                    set: Some(set),
                    ..Default::default()
                }),
            ));
        }
        let s2 = StateStore::open(dir.path().to_path_buf());
        assert_eq!(s2.snapshot_flat().get("k.v"), Some(&json!(42)));
    }

    // 执行管线测试：mock planner（不需真 LLM）。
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

    #[tokio::test]
    async fn pipeline_executes_adopted_low_risk_ops() {
        let (mut s, _d) = store();
        let mut set = HashMap::new();
        set.insert("status".to_string(), json!("done"));
        let plan = LlmPlan {
            ops: vec![op(
                "o1",
                StateOpType::Create,
                "goal#1",
                Some(StatePatch {
                    set: Some(set),
                    ..Default::default()
                }),
            )],
            reasoning: None,
            confidence: None,
        };
        let planner = MockPlanner { plan };
        let gate = DecisionGate::default();
        let report = run_reasoning_cycle(
            &planner,
            &mut s,
            &gate,
            "make goal#1 done",
            &PlanConstraints::default(),
            1000,
        )
        .await
        .unwrap();
        assert_eq!(report.planned, 1);
        assert_eq!(report.executed.len(), 1);
        assert!(report.executed[0].applied);
        // 真落到 store 了。
        assert_eq!(s.snapshot_flat().get("goal#1.status"), Some(&json!("done")));
    }

    #[tokio::test]
    async fn pipeline_holds_high_risk_delete_for_decision_not_executed() {
        let (mut s, _d) = store();
        let mut seed_set = HashMap::new();
        seed_set.insert("status".to_string(), json!("open"));
        s.apply(&op(
            "seed",
            StateOpType::Create,
            "order#1",
            Some(StatePatch {
                set: Some(seed_set),
                ..Default::default()
            }),
        ));
        let plan = LlmPlan {
            ops: vec![op("o1", StateOpType::Delete, "order#1", None)], // High → 挂起
            reasoning: None,
            confidence: None,
        };
        let planner = MockPlanner { plan };
        let gate = DecisionGate::default(); // auto_approve_high_risk=false
        let report = run_reasoning_cycle(
            &planner,
            &mut s,
            &gate,
            "delete order#1",
            &PlanConstraints::default(),
            2000,
        )
        .await
        .unwrap();
        // 高风险 delete 没被执行,进了 pending_decisions。
        assert!(report.executed.is_empty());
        assert_eq!(report.pending_decisions.len(), 1);
        assert_eq!(report.pending_decisions[0].op_id, "o1");
        // order#1 仍在(没被删)。
        assert!(s.snapshot_flat().keys().any(|k| k.starts_with("order#1")));
    }

    #[tokio::test]
    async fn pipeline_rejects_forbidden_field_op_not_executed() {
        let (mut s, _d) = store();
        let mut set = HashMap::new();
        set.insert("balance".to_string(), json!(0));
        let plan = LlmPlan {
            ops: vec![op(
                "o1",
                StateOpType::Create,
                "account#1",
                Some(StatePatch {
                    set: Some(set),
                    ..Default::default()
                }),
            )],
            reasoning: None,
            confidence: None,
        };
        let planner = MockPlanner { plan };
        let gate = DecisionGate::default();
        let c = PlanConstraints {
            forbidden_fields: vec!["balance".to_string()],
            ..Default::default()
        };
        let report = run_reasoning_cycle(&planner, &mut s, &gate, "g", &c, 3000).await.unwrap();
        assert!(report.executed.is_empty());
        assert_eq!(report.rejected.len(), 1);
        assert!(report.rejected[0].contains("forbidden field"));
        assert!(s.snapshot_flat().is_empty());
    }
}
