use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillCategory {
    TaskExecution,
    ProblemSolving,
    Communication,
    Analysis,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    Draft,
    Active,
    Deprecated,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillStep {
    pub step_id: String,
    pub order: u32,
    pub description: String,
    pub action: String,
    pub validation: String,
    pub fallback: Option<String>,
    pub estimated_time_ms: Option<u64>,
    pub critical: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillPatchType {
    StepAdded,
    StepModified,
    StepRemoved,
    PreconditionUpdated,
    FallbackAdded,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillPatch {
    pub patch_id: String,
    pub version_from: u32,
    pub version_to: u32,
    pub patch_type: SkillPatchType,
    pub description: String,
    pub changed_step_ids: Vec<String>,
    pub reason: String,
    pub applied_at: DateTime<Utc>,
    pub success_rate_before: f64,
    pub success_rate_after: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillMetrics {
    pub success_rate: f64,
    pub usage_count: u64,
    pub last_used_at: DateTime<Utc>,
    pub avg_execution_time_ms: u64,
    pub total_executions: u64,
    pub total_failures: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillExtractionMethod {
    Auto,
    Manual,
    Evolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillProvenance {
    pub source_task_ids: Vec<String>,
    pub extracted_at: DateTime<Utc>,
    pub extraction_method: SkillExtractionMethod,
    pub parent_skill_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillEvolution {
    pub patch_history: Vec<SkillPatch>,
    pub current_version: u32,
    pub last_evolved_at: DateTime<Utc>,
    pub evolution_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillIndex {
    pub semantic_vector: Option<Vec<f64>>,
    pub trigger_keywords: Vec<String>,
    pub scenario_patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillMetadata {
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillEntity {
    pub skill_id: String,
    pub agent_id: String,
    pub name: String,
    pub description: String,
    pub version: u32,
    pub category: SkillCategory,
    pub steps: Vec<SkillStep>,
    pub preconditions: Vec<String>,
    pub postconditions: Vec<String>,
    pub metrics: SkillMetrics,
    pub provenance: SkillProvenance,
    pub evolution: SkillEvolution,
    pub state: SkillState,
    pub index: SkillIndex,
    pub metadata: SkillMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SkillSummary {
    pub skill_id: String,
    pub name: String,
    pub description: String,
    pub category: SkillCategory,
    pub state: SkillState,
    pub version: u32,
    pub success_rate: f64,
    pub usage_count: u64,
    pub trigger_keywords: Vec<String>,
}

impl SkillEntity {
    pub fn is_active(&self) -> bool {
        self.state == SkillState::Active
    }
}

/// D-10：Draft → Active 晋级阈值（复用验证转正门槛）。
///
/// `usage_count >= SKILL_PROMOTE_USAGE_THRESHOLD`（=3 次）且
/// `success_rate > SKILL_PROMOTE_SUCCESS_RATE_THRESHOLD`（>0.7）才晋级。
/// 旧阈值 1（一次复用即转正）已废·改为 3 防过早晋级伪技能。
pub const SKILL_PROMOTE_USAGE_THRESHOLD: u64 = 3;
pub const SKILL_PROMOTE_SUCCESS_RATE_THRESHOLD: f64 = 0.7;

#[derive(Debug, Default, Clone)]
pub struct SkillStore {
    skills: std::collections::BTreeMap<String, SkillEntity>,
    /// D-3：skill_id → embedding（内存向量索引·pg 不可用时 fallback 相似检索）。
    embeddings: std::collections::HashMap<String, Vec<f32>>,
}

impl SkillStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_skill(&mut self, skill: SkillEntity) -> SkillEntity {
        self.skills.insert(skill.skill_id.clone(), skill.clone());
        skill
    }

    /// D-3：upsert skill + 其 embedding（内存向量索引）。
    ///
    /// 幂等：同 skill_id 覆盖。embedding 维度不做校验（调用方保证与 query embedding 同维·
    /// [`Self::search_by_similarity`] 对维度不匹配的条目跳过）。
    pub fn upsert_with_embedding(
        &mut self,
        skill: SkillEntity,
        embedding: Vec<f32>,
    ) -> SkillEntity {
        self.skills.insert(skill.skill_id.clone(), skill.clone());
        self.embeddings.insert(skill.skill_id.clone(), embedding);
        skill
    }

    /// D-3：按 embedding 余弦相似度检索 top-k 最相似 skill。
    ///
    /// 返回 `(skill_id, score)` 列表·score ∈ [-1, 1]（余弦相似度）·按 score 降序·最多 k 条。
    /// 维度不匹配的条目跳过（避免 panic）·空 embedding 的条目跳过。
    pub fn search_by_similarity(
        &self,
        query_embedding: &[f32],
        k: usize,
    ) -> Vec<(String, f64)> {
        if query_embedding.is_empty() || k == 0 {
            return Vec::new();
        }
        let mut scored: Vec<(String, f64)> = self
            .embeddings
            .iter()
            .filter_map(|(skill_id, emb)| {
                if emb.is_empty() || emb.len() != query_embedding.len() {
                    return None;
                }
                let score = cosine_similarity(query_embedding, emb);
                Some((skill_id.clone(), score))
            })
            .collect();
        // score 降序·同分按 skill_id 升序（稳定排序）。
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        scored.truncate(k);
        scored
    }

    /// D-3：获取某 skill 的 embedding（若已通过 [`upsert_with_embedding`] 存入）。
    pub fn get_embedding(&self, skill_id: &str) -> Option<&[f32]> {
        self.embeddings.get(skill_id).map(|v| v.as_slice())
    }

    /// D-3：当前已存 embedding 的 skill 数量。
    pub fn embedding_count(&self) -> usize {
        self.embeddings.len()
    }

    pub fn get_skill(&self, skill_id: &str) -> Option<&SkillEntity> {
        self.skills.get(skill_id)
    }

    pub fn update_skill(&mut self, skill_id: &str, skill: SkillEntity) -> Option<SkillEntity> {
        self.skills.insert(skill_id.to_string(), skill)
    }

    pub fn delete_skill(&mut self, skill_id: &str) -> Option<SkillEntity> {
        self.embeddings.remove(skill_id);
        self.skills.remove(skill_id)
    }

    pub fn search_skills(
        &self,
        query: &str,
        category: Option<SkillCategory>,
        state: Option<SkillState>,
    ) -> Vec<SkillEntity> {
        let query = query.to_lowercase();
        self.skills
            .values()
            .filter(|skill| {
                (query.is_empty()
                    || skill.name.to_lowercase().contains(&query)
                    || skill.description.to_lowercase().contains(&query))
                    && category.map(|item| skill.category == item).unwrap_or(true)
                    && state.map(|item| skill.state == item).unwrap_or(true)
            })
            .cloned()
            .collect()
    }

    pub fn apply_patch(&mut self, skill_id: &str, patch: SkillPatch) -> Option<SkillEntity> {
        let mut skill = self.skills.get(skill_id)?.clone();
        skill.version = patch.version_to;
        skill.evolution.current_version = patch.version_to;
        skill.evolution.last_evolved_at = patch.applied_at;
        skill.evolution.patch_history.push(patch);
        skill.metadata.updated_at = skill.evolution.last_evolved_at;
        self.skills.insert(skill_id.to_string(), skill.clone());
        Some(skill)
    }

    pub fn update_metrics(
        &mut self,
        skill_id: &str,
        success: bool,
        execution_time_ms: u64,
    ) -> Option<SkillEntity> {
        let mut skill = self.skills.get(skill_id)?.clone();
        skill.metrics.usage_count += 1;
        skill.metrics.total_executions += 1;
        if !success {
            skill.metrics.total_failures += 1;
        }
        skill.metrics.last_used_at = Utc::now();
        skill.metrics.avg_execution_time_ms =
            (skill.metrics.avg_execution_time_ms + execution_time_ms) / 2;
        skill.metrics.success_rate = if skill.metrics.total_executions > 0 {
            (skill.metrics.total_executions - skill.metrics.total_failures) as f64
                / skill.metrics.total_executions as f64
        } else {
            0.0
        };
        skill.metadata.updated_at = Utc::now();
        self.skills.insert(skill_id.to_string(), skill.clone());
        Some(skill)
    }

    /// D-10：晋级阈值检查 + 晋级（Draft → Active）。
    ///
    /// **晋级条件**（经复用验证的技能转正·V5.0 `:1422` 生成 draft、验证通过才 active）：
    /// - `state == Draft`（已 Active/Deprecated/Archived 的不动）
    /// - `metrics.usage_count >= SKILL_PROMOTE_USAGE_THRESHOLD`（=3·复用次数达阈值）
    /// - `metrics.success_rate > SKILL_PROMOTE_SUCCESS_RATE_THRESHOLD`（=0.7·成功率达标）
    ///
    /// 命中 → state Draft→Active + `metadata.updated_at` 刷新 + 返回 `Some(promoted)`。
    /// 不满足 / 已非 Draft / 不存在 → `None`（调用方据此决定是否 persist）。
    ///
    /// 单一晋级真相源：runtime `record_skill_reuse` 调此方法·不再内联判阈值。
    pub fn promote_if_qualified(&mut self, skill_id: &str) -> Option<SkillEntity> {
        let skill = self.skills.get(skill_id)?.clone();
        if skill.state != SkillState::Draft {
            return None;
        }
        if skill.metrics.usage_count >= SKILL_PROMOTE_USAGE_THRESHOLD
            && skill.metrics.success_rate > SKILL_PROMOTE_SUCCESS_RATE_THRESHOLD
        {
            let mut promoted = skill;
            promoted.state = SkillState::Active;
            promoted.metadata.updated_at = Utc::now();
            self.skills.insert(skill_id.to_string(), promoted.clone());
            Some(promoted)
        } else {
            None
        }
    }

    pub fn skill_summaries(&self) -> Vec<SkillSummary> {
        self.skills
            .values()
            .map(|skill| SkillSummary {
                skill_id: skill.skill_id.clone(),
                name: skill.name.clone(),
                description: skill.description.clone(),
                category: skill.category,
                state: skill.state,
                version: skill.version,
                success_rate: skill.metrics.success_rate,
                usage_count: skill.metrics.usage_count,
                trigger_keywords: skill.index.trigger_keywords.clone(),
            })
            .collect()
    }
}

/// D-3：余弦相似度（cosine similarity）。
///
/// `sim(a, b) = (a · b) / (||a|| * ||b||)`·返回 ∈ [-1, 1]。
/// 零向量返回 0.0（避免除零）。维度不同返回 0.0（调用方应先过滤维度不匹配的条目）。
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += (*x as f64) * (*y as f64);
        norm_a += (*x as f64) * (*x as f64);
        norm_b += (*y as f64) * (*y as f64);
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 {
        0.0
    } else {
        dot / denom
    }
}

#[derive(Debug, Clone)]
pub struct SkillRegistry {
    pub agent_id: String,
}

impl SkillRegistry {
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
        }
    }

    pub fn active_skills(&self, store: &SkillStore) -> Vec<SkillEntity> {
        store.search_skills("", None, Some(SkillState::Active))
    }

    pub fn summaries(&self, store: &SkillStore) -> Vec<SkillSummary> {
        store.skill_summaries()
    }

    pub fn find_matching_skills(
        &self,
        store: &SkillStore,
        scenario: &str,
        tools: &[String],
    ) -> Vec<SkillEntity> {
        let scenario_lower = scenario.to_lowercase();
        let mut scored: Vec<_> = self
            .active_skills(store)
            .into_iter()
            .map(|skill| {
                let mut score = 0.0;
                for keyword in &skill.index.trigger_keywords {
                    if scenario_lower.contains(&keyword.to_lowercase()) {
                        score += 0.2;
                    }
                }
                for pattern in &skill.index.scenario_patterns {
                    if scenario_lower.contains(&pattern.to_lowercase()) {
                        score += 0.3;
                    }
                }
                let skill_tools: Vec<_> =
                    skill.steps.iter().map(|step| step.action.clone()).collect();
                let overlap = tools
                    .iter()
                    .filter(|tool| skill_tools.iter().any(|item| item == *tool))
                    .count();
                if !tools.is_empty() {
                    score += overlap as f64 / tools.len() as f64 * 0.3;
                }
                score += skill.metrics.success_rate * 0.2;
                (skill, score.min(1.0))
            })
            .collect();

        scored.sort_by(|left, right| right.1.total_cmp(&left.1));
        scored
            .into_iter()
            .filter(|(_, score)| *score > 0.3)
            .map(|(skill, _)| skill)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_active_skill() {
        let now = Utc::now();
        let skill = SkillEntity {
            skill_id: "skill-1".to_string(),
            agent_id: "agent-1".to_string(),
            name: "Skill".to_string(),
            description: "desc".to_string(),
            version: 1,
            category: SkillCategory::TaskExecution,
            steps: vec![],
            preconditions: vec![],
            postconditions: vec![],
            metrics: SkillMetrics {
                success_rate: 1.0,
                usage_count: 0,
                last_used_at: now,
                avg_execution_time_ms: 0,
                total_executions: 0,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec![],
                extracted_at: now,
                extraction_method: SkillExtractionMethod::Auto,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: vec![],
                current_version: 1,
                last_evolved_at: now,
                evolution_score: 0.0,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: vec![],
                scenario_patterns: vec![],
            },
            metadata: SkillMetadata {
                created_at: now,
                updated_at: now,
                created_by: "agent-1".to_string(),
                tags: vec![],
            },
        };
        assert!(skill.is_active());
    }

    #[test]
    fn stores_and_matches_skills() {
        let now = Utc::now();
        let skill = SkillEntity {
            skill_id: "skill-1".to_string(),
            agent_id: "agent-1".to_string(),
            name: "Review".to_string(),
            description: "Review code carefully".to_string(),
            version: 1,
            category: SkillCategory::Analysis,
            steps: vec![SkillStep {
                step_id: "step-1".to_string(),
                order: 1,
                description: "Inspect diff".to_string(),
                action: "search_code".to_string(),
                validation: "done".to_string(),
                fallback: None,
                estimated_time_ms: None,
                critical: true,
            }],
            preconditions: vec![],
            postconditions: vec![],
            metrics: SkillMetrics {
                success_rate: 0.9,
                usage_count: 5,
                last_used_at: now,
                avg_execution_time_ms: 20,
                total_executions: 5,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec!["task-1".to_string()],
                extracted_at: now,
                extraction_method: SkillExtractionMethod::Auto,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: vec![],
                current_version: 1,
                last_evolved_at: now,
                evolution_score: 0.0,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: vec!["review".to_string()],
                scenario_patterns: vec!["diff".to_string()],
            },
            metadata: SkillMetadata {
                created_at: now,
                updated_at: now,
                created_by: "agent-1".to_string(),
                tags: vec![],
            },
        };
        let mut store = SkillStore::new();
        store.create_skill(skill);

        let registry = SkillRegistry::new("agent-1");
        let matches =
            registry.find_matching_skills(&store, "review diff", &["search_code".to_string()]);
        assert_eq!(matches.len(), 1);
    }

    // ---- D-3：SkillStore embedding 索引 + 余弦相似度检索 ----

    /// D-3 测试用最小 SkillEntity 工厂（仅必填字段·id 可定制）。
    fn d3_make_skill(id: &str) -> SkillEntity {
        let now = Utc::now();
        SkillEntity {
            skill_id: id.to_string(),
            agent_id: "agent-1".to_string(),
            name: format!("skill-{}", id),
            description: "desc".to_string(),
            version: 1,
            category: SkillCategory::TaskExecution,
            steps: vec![],
            preconditions: vec![],
            postconditions: vec![],
            metrics: SkillMetrics {
                success_rate: 1.0,
                usage_count: 0,
                last_used_at: now,
                avg_execution_time_ms: 0,
                total_executions: 0,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec![],
                extracted_at: now,
                extraction_method: SkillExtractionMethod::Manual,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: vec![],
                current_version: 1,
                last_evolved_at: now,
                evolution_score: 0.0,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: vec![],
                scenario_patterns: vec![],
            },
            metadata: SkillMetadata {
                created_at: now,
                updated_at: now,
                created_by: "agent-1".to_string(),
                tags: vec![],
            },
        }
    }

    #[test]
    fn d3_upsert_with_embedding_stores_skill_and_vector() {
        let mut store = SkillStore::new();
        let skill = d3_make_skill("s-1");
        let emb = vec![0.1, 0.2, 0.3, 0.4];
        let returned = store.upsert_with_embedding(skill.clone(), emb.clone());
        assert_eq!(returned.skill_id, "s-1");

        // skill 主体已入
        assert!(store.get_skill("s-1").is_some());
        // embedding 已入且可读
        assert_eq!(store.embedding_count(), 1);
        let got = store.get_embedding("s-1").expect("embedding should exist");
        assert_eq!(got.len(), 4);
        for (i, v) in emb.iter().enumerate() {
            assert!((got[i] - *v).abs() < 1e-6);
        }
    }

    #[test]
    fn d3_search_by_similarity_returns_top_k_sorted_by_score() {
        let mut store = SkillStore::new();
        // query = [1.0, 0.0]·与 s-1 完全同向(score≈1)·与 s-2 正交(score=0)·与 s-2 反向不影响
        store.upsert_with_embedding(d3_make_skill("s-1"), vec![1.0, 0.0]);
        store.upsert_with_embedding(d3_make_skill("s-2"), vec![0.0, 1.0]);
        store.upsert_with_embedding(d3_make_skill("s-3"), vec![0.9, 0.1]);

        let query = vec![1.0_f32, 0.0_f32];
        let hits = store.search_by_similarity(&query, 3);
        assert_eq!(hits.len(), 3);
        // score 降序：s-1 (1.0) > s-3 (~0.994) > s-2 (0.0)
        assert_eq!(hits[0].0, "s-1");
        assert!((hits[0].1 - 1.0).abs() < 1e-5);
        assert_eq!(hits[1].0, "s-3");
        assert!(hits[1].1 > 0.9);
        assert_eq!(hits[2].0, "s-2");
        assert!((hits[2].1 - 0.0).abs() < 1e-5);

        // top-k 截断
        let top1 = store.search_by_similarity(&query, 1);
        assert_eq!(top1.len(), 1);
        assert_eq!(top1[0].0, "s-1");
    }

    #[test]
    fn d3_upsert_with_embedding_is_idempotent() {
        let mut store = SkillStore::new();
        store.upsert_with_embedding(d3_make_skill("s-1"), vec![1.0, 0.0]);
        assert_eq!(store.embedding_count(), 1);

        // 同 skill_id 再 upsert（覆盖·不新增条目）
        store.upsert_with_embedding(d3_make_skill("s-1"), vec![0.0, 1.0]);
        assert_eq!(store.embedding_count(), 1);

        // embedding 已被新值覆盖
        let got = store.get_embedding("s-1").expect("embedding should exist");
        assert!((got[0] - 0.0).abs() < 1e-6);
        assert!((got[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn d3_search_by_similarity_skips_dimension_mismatch() {
        let mut store = SkillStore::new();
        store.upsert_with_embedding(d3_make_skill("s-2d"), vec![1.0, 0.0]);
        store.upsert_with_embedding(d3_make_skill("s-4d"), vec![1.0, 0.0, 0.0, 0.0]);

        // query 2 维·应只匹配 2 维条目·4 维条目跳过不崩
        let query = vec![1.0_f32, 0.0_f32];
        let hits = store.search_by_similarity(&query, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "s-2d");
    }

    #[test]
    fn d3_search_by_similarity_handles_empty_query_and_zero_k() {
        let mut store = SkillStore::new();
        store.upsert_with_embedding(d3_make_skill("s-1"), vec![1.0, 0.0]);

        // 空 query → 空
        let empty: Vec<f32> = vec![];
        assert!(store.search_by_similarity(&empty, 5).is_empty());
        // k=0 → 空
        assert!(store.search_by_similarity(&[1.0, 0.0], 0).is_empty());
    }

    #[test]
    fn d3_cosine_similarity_correctness() {
        // 相同向量 → 1
        let a = vec![1.0, 2.0, 3.0];
        assert!((cosine_similarity(&a, &a) - 1.0).abs() < 1e-6);

        // 正交向量 → 0
        let x = vec![1.0, 0.0];
        let y = vec![0.0, 1.0];
        assert!(cosine_similarity(&x, &y).abs() < 1e-6);

        // 反向向量 → -1
        let p = vec![1.0, 1.0];
        let n = vec![-1.0, -1.0];
        assert!((cosine_similarity(&p, &n) - (-1.0)).abs() < 1e-6);

        // 零向量 → 0（避免除零）
        let z = vec![0.0, 0.0];
        assert!(cosine_similarity(&z, &x).abs() < 1e-6);

        // 维度不同 → 0
        let d2 = vec![1.0, 0.0];
        let d3 = vec![1.0, 0.0, 0.0];
        assert!(cosine_similarity(&d2, &d3).abs() < 1e-6);
    }

    #[test]
    fn d3_delete_skill_removes_embedding() {
        let mut store = SkillStore::new();
        store.upsert_with_embedding(d3_make_skill("s-1"), vec![1.0, 0.0]);
        assert_eq!(store.embedding_count(), 1);

        let removed = store.delete_skill("s-1");
        assert!(removed.is_some());
        // embedding 同步删除
        assert_eq!(store.embedding_count(), 0);
        assert!(store.get_embedding("s-1").is_none());
        assert!(store.get_skill("s-1").is_none());

        // 删不存在的 skill → None·不崩
        assert!(store.delete_skill("nope").is_none());
    }

    #[test]
    fn d3_search_by_similarity_ties_break_by_skill_id_ascending() {
        let mut store = SkillStore::new();
        // 两个完全同向的 embedding（同 score=1.0）·skill_id 降序插入·期望升序返回
        store.upsert_with_embedding(d3_make_skill("zzz"), vec![1.0, 0.0]);
        store.upsert_with_embedding(d3_make_skill("aaa"), vec![1.0, 0.0]);

        let hits = store.search_by_similarity(&[1.0_f32, 0.0_f32], 2);
        assert_eq!(hits.len(), 2);
        // 同分·按 skill_id 升序：aaa 在前
        assert_eq!(hits[0].0, "aaa");
        assert_eq!(hits[1].0, "zzz");
    }

    // ---- D-10：promote_if_qualified 晋级阈值（usage>=3 && success_rate>0.7）----

    #[test]
    fn d10_promote_if_qualified_promotes_draft_at_threshold() {
        let mut store = SkillStore::new();
        let mut skill = d3_make_skill("s-d10-1");
        skill.state = SkillState::Draft;
        skill.metrics.usage_count = 3;
        skill.metrics.success_rate = 1.0;
        store.create_skill(skill);

        let promoted = store.promote_if_qualified("s-d10-1");
        assert!(promoted.is_some(), "usage=3 + success_rate=1.0 应晋级");
        assert_eq!(promoted.unwrap().state, SkillState::Active);
        assert_eq!(
            store.get_skill("s-d10-1").unwrap().state,
            SkillState::Active
        );
    }

    #[test]
    fn d10_promote_if_qualified_rejects_below_usage_threshold() {
        let mut store = SkillStore::new();
        let mut skill = d3_make_skill("s-d10-2");
        skill.state = SkillState::Draft;
        skill.metrics.usage_count = 2; // < 3
        skill.metrics.success_rate = 1.0;
        store.create_skill(skill);

        assert!(
            store.promote_if_qualified("s-d10-2").is_none(),
            "usage=2 < 3 不得晋级"
        );
        assert_eq!(
            store.get_skill("s-d10-2").unwrap().state,
            SkillState::Draft,
            "未达阈值应仍 Draft"
        );
    }

    #[test]
    fn d10_promote_if_qualified_rejects_low_success_rate() {
        let mut store = SkillStore::new();
        let mut skill = d3_make_skill("s-d10-3");
        skill.state = SkillState::Draft;
        skill.metrics.usage_count = 5; // >= 3
        skill.metrics.success_rate = 0.5; // <= 0.7
        store.create_skill(skill);

        assert!(
            store.promote_if_qualified("s-d10-3").is_none(),
            "success_rate=0.5 <= 0.7 不得晋级"
        );
        assert_eq!(
            store.get_skill("s-d10-3").unwrap().state,
            SkillState::Draft
        );
    }

    #[test]
    fn d10_promote_if_qualified_does_not_touch_active_skill() {
        let mut store = SkillStore::new();
        let mut skill = d3_make_skill("s-d10-4");
        skill.state = SkillState::Active; // 已 Active
        skill.metrics.usage_count = 10;
        skill.metrics.success_rate = 1.0;
        store.create_skill(skill);

        assert!(
            store.promote_if_qualified("s-d10-4").is_none(),
            "已 Active 不应再 promote"
        );
        assert_eq!(
            store.get_skill("s-d10-4").unwrap().state,
            SkillState::Active
        );
    }

    #[test]
    fn d10_promote_if_qualified_returns_none_for_missing_skill() {
        let mut store = SkillStore::new();
        assert!(
            store.promote_if_qualified("nope").is_none(),
            "不存在 → None·不崩"
        );
    }

    #[test]
    fn d10_promote_threshold_boundary_success_rate_just_above() {
        // 边界：success_rate = 0.7 + epsilon（>0.7 严格大于）→ 应晋级
        let mut store = SkillStore::new();
        let mut skill = d3_make_skill("s-d10-5");
        skill.state = SkillState::Draft;
        skill.metrics.usage_count = 3;
        skill.metrics.success_rate = 0.7 + f64::EPSILON;
        store.create_skill(skill);
        assert!(
            store.promote_if_qualified("s-d10-5").is_some(),
            "success_rate 刚好 > 0.7 应晋级"
        );
    }
}
