use agent_memory::{MemoryContent, MemoryEntity};
use agent_skill::{SkillState, SkillSummary};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotIdentity {
    pub name: String,
    pub role: String,
    pub persona: String,
    pub cultivation: String,
    pub self_driving_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotPreferences {
    pub communication_style: String,
    pub work_preferences: Vec<String>,
    pub decision_boundaries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotKnowledgeItem {
    pub concept: String,
    pub definition: String,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotSkillIndexItem {
    pub skill_id: String,
    pub name: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotTokenBudget {
    pub identity_max: usize,
    pub preferences_max: usize,
    pub knowledge_max: usize,
    pub skill_index_max: usize,
    pub total_max: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FrozenSnapshot {
    pub snapshot_id: String,
    pub agent_id: String,
    pub created_at: DateTime<Utc>,
    pub session_id: String,
    pub identity: SnapshotIdentity,
    pub preferences: SnapshotPreferences,
    pub core_knowledge: Vec<SnapshotKnowledgeItem>,
    pub skill_index: Vec<SnapshotSkillIndexItem>,
    pub token_budget: SnapshotTokenBudget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotChangeType {
    Identity,
    Preference,
    Knowledge,
    Skill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotChangeOperation {
    Add,
    Update,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotChangeStatus {
    Pending,
    Committed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotChange {
    pub change_id: String,
    pub agent_id: String,
    pub change_type: SnapshotChangeType,
    pub operation: SnapshotChangeOperation,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub status: SnapshotChangeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotSectionConfig {
    pub enabled: bool,
    pub max_tokens: usize,
    pub fields: Vec<String>,
    pub min_importance: Option<f64>,
    pub max_items: Option<usize>,
    pub max_skills: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotSections {
    pub identity: SnapshotSectionConfig,
    pub preferences: SnapshotSectionConfig,
    pub core_knowledge: SnapshotSectionConfig,
    pub skill_index: SnapshotSectionConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeferredApplicationConfig {
    pub enabled: bool,
    pub pending_changes_ttl_ms: u64,
    pub max_pending_changes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PrefixCacheProtectionConfig {
    pub enabled: bool,
    pub cache_break_detection: bool,
    pub auto_snapshot_regeneration: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SnapshotConfig {
    pub enabled: bool,
    pub snapshot_sections: SnapshotSections,
    pub deferred_application: DeferredApplicationConfig,
    pub prefix_cache_protection: PrefixCacheProtectionConfig,
}

pub fn default_snapshot_config() -> SnapshotConfig {
    SnapshotConfig {
        enabled: true,
        snapshot_sections: SnapshotSections {
            identity: SnapshotSectionConfig {
                enabled: true,
                max_tokens: 300,
                fields: vec![
                    "name".to_string(),
                    "role".to_string(),
                    "persona".to_string(),
                    "cultivation".to_string(),
                    "self_driving_level".to_string(),
                ],
                min_importance: None,
                max_items: None,
                max_skills: None,
            },
            preferences: SnapshotSectionConfig {
                enabled: true,
                max_tokens: 200,
                fields: vec![
                    "communication_style".to_string(),
                    "work_preferences".to_string(),
                    "decision_boundaries".to_string(),
                ],
                min_importance: None,
                max_items: None,
                max_skills: None,
            },
            core_knowledge: SnapshotSectionConfig {
                enabled: true,
                max_tokens: 500,
                fields: vec![],
                min_importance: Some(0.7),
                max_items: Some(10),
                max_skills: None,
            },
            skill_index: SnapshotSectionConfig {
                enabled: true,
                max_tokens: 300,
                fields: vec![],
                min_importance: None,
                max_items: None,
                max_skills: Some(20),
            },
        },
        deferred_application: DeferredApplicationConfig {
            enabled: true,
            pending_changes_ttl_ms: 86_400_000,
            max_pending_changes: 100,
        },
        prefix_cache_protection: PrefixCacheProtectionConfig {
            enabled: true,
            cache_break_detection: true,
            auto_snapshot_regeneration: true,
        },
    }
}

pub fn build_core_knowledge(
    memories: &[MemoryEntity],
    min_importance: f64,
    max_items: usize,
) -> Vec<SnapshotKnowledgeItem> {
    let mut items: Vec<_> = memories
        .iter()
        .filter_map(|memory| match &memory.content {
            MemoryContent::Semantic { semantic }
                if memory.metadata.importance >= min_importance =>
            {
                Some(SnapshotKnowledgeItem {
                    concept: semantic.concept.clone(),
                    definition: semantic.definition.clone(),
                    confidence: memory.metadata.importance,
                })
            }
            _ => None,
        })
        .collect();

    items.sort_by(|left, right| right.confidence.total_cmp(&left.confidence));
    items.truncate(max_items);
    items
}

pub fn build_skill_index(
    skills: &[SkillSummary],
    max_skills: usize,
    max_tokens: usize,
) -> Vec<SnapshotSkillIndexItem> {
    let mut active_skills: Vec<_> = skills
        .iter()
        .filter(|skill| skill.state == SkillState::Active)
        .collect();

    active_skills.sort_by(|left, right| right.usage_count.cmp(&left.usage_count));

    let mut used_tokens = 0;
    let mut items = Vec::new();

    for skill in active_skills.into_iter().take(max_skills) {
        let item = SnapshotSkillIndexItem {
            skill_id: skill.skill_id.clone(),
            name: skill.name.clone(),
            summary: skill.description.chars().take(100).collect(),
        };
        let tokens = estimate_tokens(&format!("{}: {}", item.name, item.summary));
        if used_tokens + tokens > max_tokens {
            break;
        }
        used_tokens += tokens;
        items.push(item);
    }

    items
}

pub fn estimate_tokens(text: &str) -> usize {
    text.split_whitespace()
        .count()
        .max(text.chars().count() / 4)
}

pub fn serialize_snapshot_to_prompt(snapshot: &FrozenSnapshot, config: &SnapshotConfig) -> String {
    let mut sections = Vec::new();

    if config.snapshot_sections.identity.enabled {
        sections.push(format!(
            "=== Agent Identity ===\nname: {}\nrole: {}\npersona: {}\ncultivation: {}\nself_driving_level: {}",
            snapshot.identity.name,
            snapshot.identity.role,
            snapshot.identity.persona,
            snapshot.identity.cultivation,
            snapshot.identity.self_driving_level
        ));
    }

    if config.snapshot_sections.preferences.enabled {
        sections.push(format!(
            "=== Preferences ===\ncommunication_style: {}\nwork_preferences: {}\ndecision_boundaries: {}",
            snapshot.preferences.communication_style,
            snapshot.preferences.work_preferences.join(", "),
            snapshot.preferences.decision_boundaries.join(", ")
        ));
    }

    if config.snapshot_sections.core_knowledge.enabled && !snapshot.core_knowledge.is_empty() {
        let knowledge = snapshot
            .core_knowledge
            .iter()
            .map(|item| format!("- {}: {}", item.concept, item.definition))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("=== Core Knowledge ===\n{}", knowledge));
    }

    if config.snapshot_sections.skill_index.enabled && !snapshot.skill_index.is_empty() {
        let skill_index = snapshot
            .skill_index
            .iter()
            .map(|item| format!("- {}: {}", item.name, item.summary))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("=== Learned Skills ===\n{}", skill_index));
    }

    sections.join("\n\n")
}

pub fn live_pending_changes<'a>(
    changes: &'a [SnapshotChange],
    ttl_ms: u64,
    now: DateTime<Utc>,
) -> Vec<&'a SnapshotChange> {
    changes
        .iter()
        .filter(|change| {
            change.status == SnapshotChangeStatus::Pending
                && now
                    .signed_duration_since(change.created_at)
                    .num_milliseconds()
                    < ttl_ms as i64
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct SnapshotManager {
    pub agent_id: String,
    pub config: SnapshotConfig,
    current_snapshot: Option<FrozenSnapshot>,
    pending_changes: Vec<SnapshotChange>,
}

impl SnapshotManager {
    pub fn new(agent_id: impl Into<String>, config: Option<SnapshotConfig>) -> Self {
        Self {
            agent_id: agent_id.into(),
            config: config.unwrap_or_else(default_snapshot_config),
            current_snapshot: None,
            pending_changes: Vec::new(),
        }
    }

    pub fn generate_snapshot(
        &mut self,
        snapshot_id: impl Into<String>,
        session_id: impl Into<String>,
        identity: SnapshotIdentity,
        preferences: SnapshotPreferences,
        memories: &[MemoryEntity],
        skills: &[SkillSummary],
    ) -> FrozenSnapshot {
        let core_knowledge = build_core_knowledge(
            memories,
            self.config
                .snapshot_sections
                .core_knowledge
                .min_importance
                .unwrap_or(0.7),
            self.config
                .snapshot_sections
                .core_knowledge
                .max_items
                .unwrap_or(10),
        );
        let skill_index = build_skill_index(
            skills,
            self.config
                .snapshot_sections
                .skill_index
                .max_skills
                .unwrap_or(20),
            self.config.snapshot_sections.skill_index.max_tokens,
        );

        let snapshot = FrozenSnapshot {
            snapshot_id: snapshot_id.into(),
            agent_id: self.agent_id.clone(),
            created_at: Utc::now(),
            session_id: session_id.into(),
            identity,
            preferences,
            core_knowledge,
            skill_index,
            token_budget: SnapshotTokenBudget {
                identity_max: self.config.snapshot_sections.identity.max_tokens,
                preferences_max: self.config.snapshot_sections.preferences.max_tokens,
                knowledge_max: self.config.snapshot_sections.core_knowledge.max_tokens,
                skill_index_max: self.config.snapshot_sections.skill_index.max_tokens,
                total_max: self.config.snapshot_sections.identity.max_tokens
                    + self.config.snapshot_sections.preferences.max_tokens
                    + self.config.snapshot_sections.core_knowledge.max_tokens
                    + self.config.snapshot_sections.skill_index.max_tokens,
            },
        };

        self.current_snapshot = Some(snapshot.clone());
        snapshot
    }

    pub fn current_snapshot(&self) -> Option<&FrozenSnapshot> {
        self.current_snapshot.as_ref()
    }

    pub fn add_pending_change(
        &mut self,
        change_id: impl Into<String>,
        change_type: SnapshotChangeType,
        operation: SnapshotChangeOperation,
        content: impl Into<String>,
    ) {
        self.pending_changes.push(SnapshotChange {
            change_id: change_id.into(),
            agent_id: self.agent_id.clone(),
            change_type,
            operation,
            content: content.into(),
            created_at: Utc::now(),
            status: SnapshotChangeStatus::Pending,
        });

        let max_changes = self.config.deferred_application.max_pending_changes;
        if self.pending_changes.len() > max_changes {
            let overflow = self.pending_changes.len() - max_changes;
            self.pending_changes.drain(0..overflow);
        }
    }

    pub fn pending_changes(&self) -> &[SnapshotChange] {
        &self.pending_changes
    }

    pub fn live_pending_changes(&self, now: DateTime<Utc>) -> Vec<&SnapshotChange> {
        live_pending_changes(
            &self.pending_changes,
            self.config.deferred_application.pending_changes_ttl_ms,
            now,
        )
    }

    pub fn commit_pending_changes(&mut self, now: DateTime<Utc>) -> usize {
        let live_ids: std::collections::BTreeSet<_> = self
            .live_pending_changes(now)
            .into_iter()
            .map(|change| change.change_id.clone())
            .collect();

        let mut committed = 0;
        for change in &mut self.pending_changes {
            if live_ids.contains(&change.change_id) {
                change.status = SnapshotChangeStatus::Committed;
                committed += 1;
            }
        }
        self.pending_changes
            .retain(|change| change.status == SnapshotChangeStatus::Pending);
        committed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_skill::SkillCategory;

    fn sample_skill_summary(state: SkillState, usage_count: u64) -> SkillSummary {
        SkillSummary {
            skill_id: format!("skill-{}", usage_count),
            name: "Verify".to_string(),
            description: "Run verification before shipping code".to_string(),
            category: SkillCategory::Analysis,
            state,
            version: 1,
            success_rate: 1.0,
            usage_count,
            trigger_keywords: vec!["verify".to_string()],
        }
    }

    #[test]
    fn builds_sorted_core_knowledge() {
        let mut strong =
            agent_memory::build_semantic_memory("m1", "Latency", "Keep it low", "agent", 0.9);
        let weak = agent_memory::build_semantic_memory("m2", "Cache", "Use TTL", "agent", 0.5);
        strong.metadata.importance = 0.95;

        let items = build_core_knowledge(&[weak, strong], 0.7, 10);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].concept, "Latency");
    }

    #[test]
    fn filters_skill_index_to_active_items() {
        let items = build_skill_index(
            &[
                sample_skill_summary(SkillState::Deprecated, 20),
                sample_skill_summary(SkillState::Active, 10),
            ],
            10,
            200,
        );
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn serializes_snapshot_prompt_sections() {
        let config = default_snapshot_config();
        let snapshot = FrozenSnapshot {
            snapshot_id: "snap-1".to_string(),
            agent_id: "agent-1".to_string(),
            created_at: Utc::now(),
            session_id: "session-1".to_string(),
            identity: SnapshotIdentity {
                name: "Agent".to_string(),
                role: "autonomous_agent".to_string(),
                persona: "direct".to_string(),
                cultivation: "high".to_string(),
                self_driving_level: "L3".to_string(),
            },
            preferences: SnapshotPreferences {
                communication_style: "professional".to_string(),
                work_preferences: vec!["verify".to_string()],
                decision_boundaries: vec!["no destructive ops".to_string()],
            },
            core_knowledge: vec![SnapshotKnowledgeItem {
                concept: "Latency".to_string(),
                definition: "Keep it low".to_string(),
                confidence: 0.9,
            }],
            skill_index: vec![SnapshotSkillIndexItem {
                skill_id: "skill-1".to_string(),
                name: "Verify".to_string(),
                summary: "Run tests before push".to_string(),
            }],
            token_budget: SnapshotTokenBudget {
                identity_max: 300,
                preferences_max: 200,
                knowledge_max: 500,
                skill_index_max: 300,
                total_max: 1300,
            },
        };

        let prompt = serialize_snapshot_to_prompt(&snapshot, &config);
        assert!(prompt.contains("=== Agent Identity ==="));
        assert!(prompt.contains("=== Core Knowledge ==="));
        assert!(prompt.contains("=== Learned Skills ==="));
    }

    #[test]
    fn manages_pending_changes_and_snapshot_generation() {
        let mut manager = SnapshotManager::new("agent-1", None);
        manager.add_pending_change(
            "change-1",
            SnapshotChangeType::Knowledge,
            SnapshotChangeOperation::Add,
            "new fact",
        );

        let snapshot = manager.generate_snapshot(
            "snap-1",
            "session-1",
            SnapshotIdentity {
                name: "Agent".to_string(),
                role: "autonomous_agent".to_string(),
                persona: "".to_string(),
                cultivation: "".to_string(),
                self_driving_level: "L3".to_string(),
            },
            SnapshotPreferences {
                communication_style: "direct".to_string(),
                work_preferences: vec![],
                decision_boundaries: vec![],
            },
            &[agent_memory::build_semantic_memory(
                "m1", "Latency", "Keep low", "agent", 0.9,
            )],
            &[sample_skill_summary(SkillState::Active, 10)],
        );

        assert_eq!(snapshot.agent_id, "agent-1");
        assert_eq!(manager.current_snapshot().unwrap().snapshot_id, "snap-1");
        assert_eq!(manager.commit_pending_changes(Utc::now()), 1);
    }
}
