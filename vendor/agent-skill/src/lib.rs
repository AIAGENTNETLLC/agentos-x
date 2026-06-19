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

#[derive(Debug, Default, Clone)]
pub struct SkillStore {
    skills: std::collections::BTreeMap<String, SkillEntity>,
}

impl SkillStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_skill(&mut self, skill: SkillEntity) -> SkillEntity {
        self.skills.insert(skill.skill_id.clone(), skill.clone());
        skill
    }

    pub fn get_skill(&self, skill_id: &str) -> Option<&SkillEntity> {
        self.skills.get(skill_id)
    }

    pub fn update_skill(&mut self, skill_id: &str, skill: SkillEntity) -> Option<SkillEntity> {
        self.skills.insert(skill_id.to_string(), skill)
    }

    pub fn delete_skill(&mut self, skill_id: &str) -> Option<SkillEntity> {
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
}
