use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryType {
    Episodic,
    Semantic,
    Procedural,
    Experiential,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    Active,
    Archived,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemporalPeriod {
    Instant,
    Short,
    Medium,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryRelationType {
    Caused,
    Related,
    Contradicts,
    Supports,
    References,
    DependsOn,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryMetadata {
    pub importance: f64,
    pub access_count: u64,
    pub last_accessed: DateTime<Utc>,
    pub decay_rate: f64,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TemporalIndex {
    pub timestamp: DateTime<Utc>,
    pub period: Option<TemporalPeriod>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryAssociation {
    pub entity_id: String,
    pub relation_type: MemoryRelationType,
    pub strength: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryIndex {
    pub temporal: TemporalIndex,
    pub semantic_vector: Option<Vec<f64>>,
    pub associations: Vec<MemoryAssociation>,
    pub scenarios: Vec<String>,
    pub emotions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryState {
    pub status: MemoryStatus,
    pub consolidation_level: u32,
    pub retrieval_cues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EpisodeRecord {
    pub timestamp: DateTime<Utc>,
    pub scenario: String,
    pub actors: Vec<String>,
    pub actions: Vec<String>,
    pub outcome: String,
    pub emotions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SemanticRecord {
    pub concept: String,
    pub definition: String,
    pub properties: serde_json::Value,
    pub relations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProceduralRecord {
    pub skill: String,
    pub steps: Vec<String>,
    pub preconditions: Vec<String>,
    pub postconditions: Vec<String>,
    pub success_rate: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExperientialResult {
    Success,
    Failure,
    Partial,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ExperientialRecord {
    pub task_id: String,
    pub scenario: String,
    pub context: serde_json::Value,
    pub actions: Vec<serde_json::Value>,
    pub result: ExperientialResult,
    pub reward: f64,
    pub lessons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MemoryContent {
    Episodic { episode: EpisodeRecord },
    Semantic { semantic: SemanticRecord },
    Procedural { procedural: ProceduralRecord },
    Experiential { experiential: ExperientialRecord },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryEntity {
    pub entity_id: String,
    pub entity_type: String,
    pub content: MemoryContent,
    pub metadata: MemoryMetadata,
    pub index: MemoryIndex,
    pub state: MemoryState,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryWeight {
    pub base: f64,
    pub activation: f64,
    pub frequency: f64,
    pub recency: f64,
    pub context_score: f64,
    pub final_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RememberInput {
    pub memory_type: MemoryType,
    pub content: String,
    pub importance: Option<f64>,
    pub scenarios: Vec<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RecallQuery {
    pub query: String,
    pub memory_type: Option<MemoryType>,
    pub limit: Option<u32>,
    pub min_importance: Option<f64>,
    pub scenarios: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct MemoryStats {
    pub total: u64,
    pub by_type: std::collections::BTreeMap<String, u64>,
    pub by_status: std::collections::BTreeMap<String, u64>,
}

impl MemoryContent {
    pub fn memory_type(&self) -> MemoryType {
        match self {
            Self::Episodic { .. } => MemoryType::Episodic,
            Self::Semantic { .. } => MemoryType::Semantic,
            Self::Procedural { .. } => MemoryType::Procedural,
            Self::Experiential { .. } => MemoryType::Experiential,
        }
    }
}

impl MemoryEntity {
    pub fn is_active(&self) -> bool {
        self.state.status == MemoryStatus::Active
    }

    pub fn apply_decay(&self, now: DateTime<Utc>) -> Self {
        let age = now.signed_duration_since(self.metadata.last_accessed);
        let elapsed_seconds = age.num_seconds().max(0) as f64;
        let new_importance = (self.metadata.importance
            * (1.0 - self.metadata.decay_rate * elapsed_seconds))
            .max(0.0);

        let mut updated = self.clone();
        updated.metadata.importance = new_importance;
        updated.metadata.last_accessed = now;
        updated
    }

    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        match self.metadata.expires_at {
            Some(expires_at) => expires_at <= now,
            None => false,
        }
    }
}

impl MemoryWeight {
    pub fn new(
        base: f64,
        activation: f64,
        frequency: f64,
        recency: f64,
        context_score: f64,
    ) -> Self {
        let final_score =
            0.4 * activation + 0.3 * (1.0 + frequency).ln() + 0.2 * recency + 0.1 * context_score;

        Self {
            base,
            activation,
            frequency,
            recency,
            context_score,
            final_score,
        }
    }

    pub fn decay_recency(last_accessed: DateTime<Utc>, now: DateTime<Utc>, decay_rate: f64) -> f64 {
        let elapsed = now
            .signed_duration_since(last_accessed)
            .num_seconds()
            .max(0) as f64;
        (-decay_rate * elapsed).exp()
    }
}

pub fn build_semantic_memory(
    entity_id: impl Into<String>,
    concept: impl Into<String>,
    definition: impl Into<String>,
    created_by: impl Into<String>,
    importance: f64,
) -> MemoryEntity {
    let now = Utc::now();
    let concept = concept.into();

    MemoryEntity {
        entity_id: entity_id.into(),
        entity_type: "memory".to_string(),
        content: MemoryContent::Semantic {
            semantic: SemanticRecord {
                concept: concept.clone(),
                definition: definition.into(),
                properties: serde_json::json!({}),
                relations: vec![],
            },
        },
        metadata: MemoryMetadata {
            importance,
            access_count: 0,
            last_accessed: now,
            decay_rate: 0.0001,
            created_at: now,
            created_by: created_by.into(),
            expires_at: None,
        },
        index: MemoryIndex {
            temporal: TemporalIndex {
                timestamp: now,
                period: Some(TemporalPeriod::Medium),
            },
            semantic_vector: None,
            associations: vec![],
            scenarios: vec![],
            emotions: vec![],
        },
        state: MemoryState {
            status: MemoryStatus::Active,
            consolidation_level: 1,
            retrieval_cues: vec![concept],
        },
    }
}

pub fn summarize_memory_content(memory: &MemoryEntity) -> String {
    match &memory.content {
        MemoryContent::Episodic { episode } => episode.outcome.clone(),
        MemoryContent::Semantic { semantic } => {
            format!("{}: {}", semantic.concept, semantic.definition)
        }
        MemoryContent::Procedural { procedural } => procedural.skill.clone(),
        MemoryContent::Experiential { experiential } => experiential.lessons.join("; "),
    }
}

pub fn classify_memory_target(memory: &MemoryEntity) -> &'static str {
    match &memory.content {
        MemoryContent::Episodic { episode } => {
            if episode
                .actions
                .iter()
                .any(|action| action.contains("decide") || action.contains("chose"))
            {
                "decision"
            } else if !episode.emotions.is_empty() {
                "preference"
            } else {
                "fact"
            }
        }
        MemoryContent::Semantic { .. } => "fact",
        MemoryContent::Procedural { .. } => "skill_reference",
        MemoryContent::Experiential { experiential } => {
            if experiential
                .lessons
                .iter()
                .any(|lesson| lesson.contains("prefer") || lesson.contains("should"))
            {
                "preference"
            } else {
                "decision"
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    memories: std::collections::BTreeMap<String, MemoryEntity>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_memory(&mut self, memory: MemoryEntity) -> MemoryEntity {
        self.memories
            .insert(memory.entity_id.clone(), memory.clone());
        memory
    }

    pub fn get_memory(&self, entity_id: &str) -> Option<&MemoryEntity> {
        self.memories.get(entity_id)
    }

    pub fn update_memory(&mut self, entity_id: &str, memory: MemoryEntity) -> Option<MemoryEntity> {
        self.memories.insert(entity_id.to_string(), memory)
    }

    pub fn delete_memory(&mut self, entity_id: &str) -> Option<MemoryEntity> {
        self.memories.remove(entity_id)
    }

    pub fn search_memories(
        &self,
        memory_type: Option<MemoryType>,
        status: Option<MemoryStatus>,
        scenario: Option<&str>,
        limit: Option<usize>,
    ) -> Vec<MemoryEntity> {
        let mut results: Vec<_> = self
            .memories
            .values()
            .filter(|memory| {
                memory_type
                    .map(|kind| memory.content.memory_type() == kind)
                    .unwrap_or(true)
                    && status
                        .map(|state| memory.state.status == state)
                        .unwrap_or(true)
                    && scenario
                        .map(|scenario_name| {
                            memory
                                .index
                                .scenarios
                                .iter()
                                .any(|item| item == scenario_name)
                        })
                        .unwrap_or(true)
            })
            .cloned()
            .collect();

        results.sort_by(|left, right| right.metadata.created_at.cmp(&left.metadata.created_at));
        if let Some(limit) = limit {
            results.truncate(limit);
        }
        results
    }

    pub fn stats(&self) -> MemoryStats {
        let mut by_type = std::collections::BTreeMap::new();
        let mut by_status = std::collections::BTreeMap::new();

        for memory in self.memories.values() {
            *by_type
                .entry(format!("{:?}", memory.content.memory_type()).to_lowercase())
                .or_insert(0) += 1;
            *by_status
                .entry(format!("{:?}", memory.state.status).to_lowercase())
                .or_insert(0) += 1;
        }

        MemoryStats {
            total: self.memories.len() as u64,
            by_type,
            by_status,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn calculates_weight_score() {
        let weight = MemoryWeight::new(0.5, 1.2, 4.0, 0.8, 0.3);
        assert!(weight.final_score > 0.0);
    }

    #[test]
    fn decays_memory_importance() {
        let mut memory = build_semantic_memory("mem-1", "Latency", "Keep it low", "agent-1", 1.0);
        memory.metadata.last_accessed = Utc::now() - Duration::seconds(5);
        memory.metadata.decay_rate = 0.01;

        let decayed = memory.apply_decay(Utc::now());
        assert!(decayed.metadata.importance < 1.0);
    }

    #[test]
    fn classifies_experiential_preference() {
        let now = Utc::now();
        let memory = MemoryEntity {
            entity_id: "mem-2".to_string(),
            entity_type: "memory".to_string(),
            content: MemoryContent::Experiential {
                experiential: ExperientialRecord {
                    task_id: "task-1".to_string(),
                    scenario: "review".to_string(),
                    context: serde_json::json!({}),
                    actions: vec![],
                    result: ExperientialResult::Success,
                    reward: 1.0,
                    lessons: vec!["should verify before commit".to_string()],
                },
            },
            metadata: MemoryMetadata {
                importance: 0.8,
                access_count: 0,
                last_accessed: now,
                decay_rate: 0.0001,
                created_at: now,
                created_by: "agent-1".to_string(),
                expires_at: None,
            },
            index: MemoryIndex {
                temporal: TemporalIndex {
                    timestamp: now,
                    period: Some(TemporalPeriod::Short),
                },
                semantic_vector: None,
                associations: vec![],
                scenarios: vec!["review".to_string()],
                emotions: vec![],
            },
            state: MemoryState {
                status: MemoryStatus::Active,
                consolidation_level: 1,
                retrieval_cues: vec![],
            },
        };

        assert_eq!(classify_memory_target(&memory), "preference");
    }

    #[test]
    fn stores_and_filters_memories() {
        let mut store = MemoryStore::new();
        let memory = build_semantic_memory("mem-3", "OAuth", "Use shared auth", "agent-1", 0.9);
        store.create_memory(memory);

        let results = store.search_memories(
            Some(MemoryType::Semantic),
            Some(MemoryStatus::Active),
            None,
            Some(10),
        );

        assert_eq!(results.len(), 1);
        assert_eq!(store.stats().total, 1);
    }
}
