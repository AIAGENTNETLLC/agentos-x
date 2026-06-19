//! 活供给池（live supply index）— share 骨架 ②供给回路的世界状态。
//!
//! 形态权威：`SHARE_BUILD_GUIDE_搭建指南.md` 器官⑤「供给登记 · SupplyRegistry（活索引）」。
//!
//! [`CapabilityRegistry`](crate::CapabilityRegistry) 是**声明目录**（备案了什么能力）；
//! 本模块 [`SupplyIndex`] 是**活索引**（这些能力的供给实例现在能不能用、几分）——
//! 它被回路持续读写，不是被调的端点：
//! - **供给登记回路** `admit`（备案不审批·前缀门防冒名）/ `set_health`（探测结果）/ `evict`（churn 死供给）。
//! - **健康探测回路** `due_for_probe` 取到期供给 → 探 → `set_health`。
//! - **信任器官** `set_score`（信誉分）。
//! - **撮合内核（读）** `healthy_candidates` 只取 `Healthy|Degraded` 的供给做候选。
//!
//! 纪律（同 `share-algo`）：纯状态机、零 I/O、**时间戳由调用方传入**（`now_ms` = unix 毫秒），
//! 确定性可单测；探测/发事实/PG 持久化由承载它的 daemon（器官）负责，不在本层。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{CapabilityRecord, Health, RegistryError};

/// 一条供给实例 = 声明 record + 活性维度（被回路读写）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupplyInstance {
    /// 能力声明（id/kind/provider/bindings/pricing/delegation）。
    pub record: CapabilityRecord,
    /// 活健康（权威实时态；record.health 仅声明默认）。
    pub health: Health,
    /// 上次探测时间（unix ms）；未探过为 None。
    pub last_probed_at_ms: Option<i64>,
    /// 连续探测成功 / 失败计数（churn 与探频自适应据此）。
    pub probe_streak_ok: u32,
    pub probe_streak_fail: u32,
    /// 准入时间（unix ms）。
    pub admitted_at_ms: i64,
    /// 信誉分（信任器官写；撮合排序读）。初始中性低信任 0.33。
    pub score: f64,
}

impl SupplyInstance {
    fn new(record: CapabilityRecord, now_ms: i64) -> Self {
        Self {
            record,
            health: Health::Declared,
            last_probed_at_ms: None,
            probe_streak_ok: 0,
            probe_streak_fail: 0,
            admitted_at_ms: now_ms,
            score: 1.0 / 3.0,
        }
    }

    /// 撮合可见：只有 Healthy/Degraded 进候选（Declared 未探、Down 不可用）。
    pub fn is_matchable(&self) -> bool {
        matches!(self.health, Health::Healthy | Health::Degraded)
    }
}

/// 活供给池：id → 供给实例。可整体 serde 进世界状态（PG/Redis 由 daemon 落）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SupplyIndex {
    instances: BTreeMap<String, SupplyInstance>,
}

impl SupplyIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// 准入一条供给（备案不审批）。仅校验 id 以 provider 前缀打头（防冒名占坑，
    /// 复用 [`CapabilityRegistry::register`](crate::CapabilityRegistry::register) 同门）。
    /// 已存在则刷新声明、保留活性状态（重新备案不清零信誉/探测历史）。
    pub fn admit(&mut self, record: CapabilityRecord, now_ms: i64) -> Result<(), RegistryError> {
        let expected_prefix = format!("{}.", record.provider);
        if !record.id.starts_with(&expected_prefix) {
            return Err(RegistryError::PrefixMismatch {
                id: record.id.clone(),
                provider: record.provider.clone(),
            });
        }
        match self.instances.get_mut(&record.id) {
            Some(existing) => existing.record = record, // 刷新声明，保活性
            None => {
                let id = record.id.clone();
                self.instances.insert(id, SupplyInstance::new(record, now_ms));
            }
        }
        Ok(())
    }

    /// 写探测结果：更新 health + streak + last_probed_at。返回 health 是否变化（变了才发事实）。
    pub fn set_health(&mut self, id: &str, health: Health, now_ms: i64) -> Option<bool> {
        let inst = self.instances.get_mut(id)?;
        let changed = inst.health != health;
        inst.health = health;
        inst.last_probed_at_ms = Some(now_ms);
        match health {
            Health::Healthy => {
                inst.probe_streak_ok = inst.probe_streak_ok.saturating_add(1);
                inst.probe_streak_fail = 0;
            }
            Health::Down => {
                inst.probe_streak_fail = inst.probe_streak_fail.saturating_add(1);
                inst.probe_streak_ok = 0;
            }
            // Degraded：抖动，不重置任一 streak（保留趋势）；Declared：不该由探测写，忽略计数。
            Health::Degraded | Health::Declared => {}
        }
        Some(changed)
    }

    /// 信任器官写信誉分。
    pub fn set_score(&mut self, id: &str, score: f64) -> bool {
        match self.instances.get_mut(id) {
            Some(inst) => {
                inst.score = score;
                true
            }
            None => false,
        }
    }

    /// 到期该探测的供给 id：从未探过的、或距上次探测超过 `interval_ms` 的。
    pub fn due_for_probe(&self, now_ms: i64, interval_ms: i64) -> Vec<String> {
        self.instances
            .values()
            .filter(|inst| match inst.last_probed_at_ms {
                None => true,
                Some(t) => now_ms - t >= interval_ms,
            })
            .map(|inst| inst.record.id.clone())
            .collect()
    }

    /// 连续探测失败 ≥ n 的供给（churn 候选）。
    pub fn where_fail_streak_ge(&self, n: u32) -> Vec<String> {
        self.instances
            .values()
            .filter(|inst| inst.probe_streak_fail >= n)
            .map(|inst| inst.record.id.clone())
            .collect()
    }

    /// 逐出活池（churn）。返回是否真的存在过。
    pub fn evict(&mut self, id: &str) -> bool {
        self.instances.remove(id).is_some()
    }

    /// 撮合内核读：可撮合候选（Healthy|Degraded）。
    pub fn healthy_candidates(&self) -> impl Iterator<Item = &SupplyInstance> {
        self.instances.values().filter(|inst| inst.is_matchable())
    }

    /// 按象限取可撮合候选（撮合常按 kind 找供给）。
    pub fn matchable_by_kind(
        &self,
        kind: crate::CapabilityKind,
    ) -> impl Iterator<Item = &SupplyInstance> {
        self.instances
            .values()
            .filter(move |inst| inst.is_matchable() && inst.record.kind == kind)
    }

    pub fn get(&self, id: &str) -> Option<&SupplyInstance> {
        self.instances.get(id)
    }

    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CapabilityKind;

    fn rec(id: &str, provider: &str) -> CapabilityRecord {
        CapabilityRecord::new(id, CapabilityKind::Tool, provider, "test")
    }

    #[test]
    fn admit_then_declared_not_matchable() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.flight.search", "air"), 1000).unwrap();
        assert_eq!(idx.len(), 1);
        // 刚准入 = Declared = 还不能被撮合（没探过）
        assert!(!idx.get("air.flight.search").unwrap().is_matchable());
        assert_eq!(idx.healthy_candidates().count(), 0);
    }

    #[test]
    fn admit_rejects_prefix_mismatch() {
        let mut idx = SupplyIndex::new();
        let err = idx.admit(rec("air.flight.search", "hotel"), 1000).unwrap_err();
        assert!(matches!(err, RegistryError::PrefixMismatch { .. }));
    }

    #[test]
    fn admit_idempotent_preserves_activity() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.x", "air"), 1000).unwrap();
        idx.set_health("air.x", Health::Healthy, 2000);
        idx.set_score("air.x", 0.9);
        // 重新备案不清零信誉/健康
        idx.admit(rec("air.x", "air"), 3000).unwrap();
        let inst = idx.get("air.x").unwrap();
        assert_eq!(inst.score, 0.9);
        assert_eq!(inst.health, Health::Healthy);
        assert_eq!(inst.admitted_at_ms, 1000); // 不重置准入时间
    }

    #[test]
    fn probe_health_becomes_matchable_and_reports_change() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.x", "air"), 1000).unwrap();
        let changed = idx.set_health("air.x", Health::Healthy, 2000).unwrap();
        assert!(changed, "Declared→Healthy 应报变化");
        assert!(idx.get("air.x").unwrap().is_matchable());
        assert_eq!(idx.healthy_candidates().count(), 1);
        // 再探还是 Healthy → 不报变化（不必发事实）
        assert_eq!(idx.set_health("air.x", Health::Healthy, 3000), Some(false));
        assert_eq!(idx.get("air.x").unwrap().probe_streak_ok, 2);
    }

    #[test]
    fn fail_streak_drives_churn() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.x", "air"), 1000).unwrap();
        for t in 1..=3 {
            idx.set_health("air.x", Health::Down, 1000 + t);
        }
        assert_eq!(idx.get("air.x").unwrap().probe_streak_fail, 3);
        let churn = idx.where_fail_streak_ge(3);
        assert_eq!(churn, vec!["air.x".to_string()]);
        assert!(idx.evict("air.x"));
        assert_eq!(idx.len(), 0);
    }

    #[test]
    fn healthy_resets_fail_streak() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.x", "air"), 1000).unwrap();
        idx.set_health("air.x", Health::Down, 2000);
        idx.set_health("air.x", Health::Down, 3000);
        idx.set_health("air.x", Health::Healthy, 4000); // 恢复
        assert_eq!(idx.get("air.x").unwrap().probe_streak_fail, 0);
        assert_eq!(idx.where_fail_streak_ge(1).len(), 0);
    }

    #[test]
    fn due_for_probe_picks_unprobed_and_stale() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.x", "air"), 1000).unwrap();
        idx.admit(rec("air.y", "air"), 1000).unwrap();
        idx.set_health("air.y", Health::Healthy, 5000); // y 刚探过
        // interval=1000：x 没探过(due) + y 在 5500 时距上次 500ms(未到)
        let due = idx.due_for_probe(5500, 1000);
        assert_eq!(due, vec!["air.x".to_string()]);
        // 到 6000：y 距上次 1000ms(到期)
        let due2 = idx.due_for_probe(6000, 1000);
        assert!(due2.contains(&"air.y".to_string()));
    }

    #[test]
    fn matchable_by_kind_filters() {
        let mut idx = SupplyIndex::new();
        idx.admit(CapabilityRecord::new("air.tool", CapabilityKind::Tool, "air", "t"), 1000)
            .unwrap();
        idx.admit(CapabilityRecord::new("air.res", CapabilityKind::Resource, "air", "r"), 1000)
            .unwrap();
        idx.set_health("air.tool", Health::Healthy, 2000);
        idx.set_health("air.res", Health::Healthy, 2000);
        assert_eq!(idx.matchable_by_kind(CapabilityKind::Tool).count(), 1);
        assert_eq!(idx.matchable_by_kind(CapabilityKind::Resource).count(), 1);
    }

    #[test]
    fn serde_roundtrip() {
        let mut idx = SupplyIndex::new();
        idx.admit(rec("air.x", "air"), 1000).unwrap();
        idx.set_health("air.x", Health::Healthy, 2000);
        let json = serde_json::to_string(&idx).unwrap();
        let back: SupplyIndex = serde_json::from_str(&json).unwrap();
        assert_eq!(back.get("air.x").unwrap().health, Health::Healthy);
    }
}
