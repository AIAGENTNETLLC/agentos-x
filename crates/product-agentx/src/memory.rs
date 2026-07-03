use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("snapshot not found: {0}")]
    SnapshotNotFound(String),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("memory full: {0} entries, limit {1}")]
    MemoryFull(usize, usize),
    #[error("invalid snapshot: {0}")]
    InvalidSnapshot(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryType {
    Episodic,
    Semantic,
    Procedural,
    Working,
    LongTerm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPriority {
    Low,
    Normal,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryWeightState {
    pub importance: f64,
    pub activation: f64,
    pub frequency: f64,
    pub recency: f64,
    pub context_score: f64,
    pub priority_weight: f64,
    pub decay_rate: f64,
    pub final_score: f64,
    pub calculated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryRecallQuery {
    pub query: String,
    pub memory_type: Option<MemoryType>,
    pub tags: Vec<String>,
    pub scenarios: Vec<String>,
    pub limit: usize,
    pub min_weight: Option<f64>,
    pub include_expired: bool,
}

impl MemoryRecallQuery {
    pub fn new(query: &str) -> Self {
        Self {
            query: query.to_string(),
            memory_type: None,
            tags: Vec::new(),
            scenarios: Vec::new(),
            limit: 10,
            min_weight: None,
            include_expired: false,
        }
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit.max(1);
        self
    }

    pub fn with_memory_type(mut self, memory_type: MemoryType) -> Self {
        self.memory_type = Some(memory_type);
        self
    }

    pub fn with_tags(mut self, tags: Vec<&str>) -> Self {
        self.tags = tags.into_iter().map(|tag| tag.to_string()).collect();
        self
    }

    pub fn with_scenarios(mut self, scenarios: Vec<&str>) -> Self {
        self.scenarios = scenarios
            .into_iter()
            .map(|scenario| scenario.to_string())
            .collect();
        self
    }

    pub fn with_min_weight(mut self, min_weight: f64) -> Self {
        self.min_weight = Some(min_weight);
        self
    }

    pub fn include_expired(mut self, include_expired: bool) -> Self {
        self.include_expired = include_expired;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryRecallResult {
    pub entry_id: String,
    pub memory_type: MemoryType,
    pub key: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source: String,
    pub weight: MemoryWeightState,
    pub evidence_refs: Vec<String>,
    pub metadata: HashMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotStatus {
    Active,
    Archived,
    Compacted,
    Restored,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryEntry {
    pub entry_id: String,
    pub memory_type: MemoryType,
    pub priority: MemoryPriority,
    pub key: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source: String,
    pub created_at: DateTime<Utc>,
    pub accessed_at: DateTime<Utc>,
    pub access_count: u64,
    pub expires_at: Option<DateTime<Utc>>,
    pub metadata: HashMap<String, String>,
    /// F3：L2-normalized 语义向量。None 表示该 entry 在 store 时无 embedding provider，
    /// recall 时降级走 keyword scoring。维度由生成时的 provider 决定，
    /// metadata 里 `embedding_provider` / `embedding_dim` 字段记录。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_vector: Option<Vec<f32>>,
}

impl MemoryEntry {
    pub fn new(memory_type: MemoryType, key: &str, content: &str, source: &str) -> Self {
        Self {
            entry_id: format!("mem-{}", uuid::Uuid::new_v4()),
            memory_type,
            priority: MemoryPriority::Normal,
            key: key.to_string(),
            content: content.to_string(),
            tags: Vec::new(),
            source: source.to_string(),
            created_at: Utc::now(),
            accessed_at: Utc::now(),
            access_count: 0,
            expires_at: None,
            metadata: HashMap::new(),
            semantic_vector: None,
        }
    }

    pub fn with_priority(mut self, priority: MemoryPriority) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_tags(mut self, tags: Vec<&str>) -> Self {
        self.tags = tags.into_iter().map(|t| t.to_string()).collect();
        self
    }

    pub fn with_expiry(mut self, ttl_seconds: u64) -> Self {
        self.expires_at = Some(self.created_at + chrono::Duration::seconds(ttl_seconds as i64));
        self
    }

    pub fn with_metadata(mut self, key: &str, value: &str) -> Self {
        self.metadata.insert(key.to_string(), value.to_string());
        self
    }

    pub fn touch(&mut self) {
        self.accessed_at = Utc::now();
        self.access_count += 1;
    }

    pub fn is_expired(&self) -> bool {
        self.expires_at.map(|exp| Utc::now() > exp).unwrap_or(false)
    }

    pub fn relevance_score(&self) -> f64 {
        let age_hours = (Utc::now() - self.created_at).num_hours() as f64;
        let recency_hours = (Utc::now() - self.accessed_at).num_hours() as f64;
        let priority_weight = self.priority_weight();
        let access_weight = (self.access_count as f64).ln().max(0.0) + 1.0;
        priority_weight * access_weight / (1.0 + age_hours * 0.01 + recency_hours * 0.05)
    }

    pub fn priority_weight(&self) -> f64 {
        match self.priority {
            MemoryPriority::Critical => 4.0,
            MemoryPriority::High => 3.0,
            MemoryPriority::Normal => 2.0,
            MemoryPriority::Low => 1.0,
        }
    }

    pub fn weight_state(&self, query: &str, scenarios: &[String]) -> MemoryWeightState {
        let now = Utc::now();
        let priority_weight = self.priority_weight();
        let importance = self
            .metadata
            .get("importance")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(priority_weight / 4.0)
            .clamp(0.0, 1.0);
        let activation = self.activation_score(query);
        let frequency = (self.access_count as f64 + 1.0).ln();
        let decay_rate = self
            .metadata
            .get("decay_rate")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0001);
        let elapsed_seconds = now
            .signed_duration_since(self.accessed_at)
            .num_seconds()
            .max(0) as f64;
        let recency = (-decay_rate * elapsed_seconds).exp().clamp(0.0, 1.0);
        let context_score = self.context_score(scenarios);
        let weighted = 0.28 * importance
            + 0.24 * activation
            + 0.16 * frequency.min(1.0)
            + 0.18 * recency
            + 0.14 * context_score;
        let final_score = (weighted * (1.0 + priority_weight / 8.0)).min(1.0);

        MemoryWeightState {
            importance,
            activation,
            frequency,
            recency,
            context_score,
            priority_weight,
            decay_rate,
            final_score,
            calculated_at: now,
        }
    }

    fn activation_score(&self, query: &str) -> f64 {
        let normalized = query.trim().to_lowercase();
        if normalized.is_empty() {
            return 0.5;
        }
        let haystacks = [
            self.key.to_lowercase(),
            self.content.to_lowercase(),
            self.tags.join(" ").to_lowercase(),
        ];
        if haystacks.iter().any(|item| item.contains(&normalized)) {
            return 1.0;
        }
        let terms: Vec<_> = normalized
            .split_whitespace()
            .filter(|term| !term.is_empty())
            .collect();
        if terms.is_empty() {
            return 0.5;
        }
        let matched = terms
            .iter()
            .filter(|term| haystacks.iter().any(|item| item.contains(**term)))
            .count();
        matched as f64 / terms.len() as f64
    }

    fn context_score(&self, scenarios: &[String]) -> f64 {
        if scenarios.is_empty() {
            return 0.5;
        }
        let context = format!(
            "{} {} {}",
            self.tags.join(" "),
            self.metadata.get("scenario").cloned().unwrap_or_default(),
            self.metadata.get("task_id").cloned().unwrap_or_default()
        )
        .to_lowercase();
        let matched = scenarios
            .iter()
            .filter(|scenario| context.contains(&scenario.to_lowercase()))
            .count();
        matched as f64 / scenarios.len() as f64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemorySnapshot {
    pub snapshot_id: String,
    pub agent_agin: String,
    pub status: SnapshotStatus,
    pub entries: Vec<MemoryEntry>,
    pub total_entries: u32,
    pub created_at: DateTime<Utc>,
    pub restored_at: Option<DateTime<Utc>>,
    pub label: String,
    pub description: Option<String>,
    pub checksum: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub profile: Option<MemoryProfile>,
    #[serde(default)]
    pub weights: HashMap<String, MemoryWeightState>,
}

impl MemorySnapshot {
    pub fn new(agent_agin: &str, entries: Vec<MemoryEntry>, label: &str) -> Self {
        Self::new_with_context(agent_agin, entries, label, "manual", None)
    }

    pub fn new_with_context(
        agent_agin: &str,
        entries: Vec<MemoryEntry>,
        label: &str,
        reason: &str,
        profile: Option<MemoryProfile>,
    ) -> Self {
        let total_entries = entries.len() as u32;
        let content = serde_json::to_string(&entries).unwrap_or_default();
        let checksum = {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(content.as_bytes());
            format!("{:x}", hasher.finalize())
        };
        let size_bytes = content.len() as u64;
        let weights = entries
            .iter()
            .map(|entry| {
                (
                    entry.entry_id.clone(),
                    entry.weight_state("", &Vec::<String>::new()),
                )
            })
            .collect();

        Self {
            snapshot_id: format!("snap-{}", uuid::Uuid::new_v4()),
            agent_agin: agent_agin.to_string(),
            status: SnapshotStatus::Active,
            entries,
            total_entries,
            created_at: Utc::now(),
            restored_at: None,
            label: label.to_string(),
            description: None,
            checksum,
            size_bytes,
            reason: reason.to_string(),
            profile,
            weights,
        }
    }

    pub fn mark_restored(&mut self) {
        self.status = SnapshotStatus::Restored;
        self.restored_at = Some(Utc::now());
    }

    pub fn mark_archived(&mut self) {
        self.status = SnapshotStatus::Archived;
    }

    pub fn mark_compacted(&mut self) {
        self.status = SnapshotStatus::Compacted;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryProfile {
    pub agent_agin: String,
    pub max_entries: usize,
    pub max_snapshot_bytes: u64,
    pub auto_snapshot_enabled: bool,
    pub snapshot_interval_ms: u64,
    pub retention_days: u64,
    pub total_entries: u64,
    pub total_snapshots: u64,
    pub last_snapshot_at: Option<DateTime<Utc>>,
}

impl MemoryProfile {
    pub fn new(agent_agin: &str) -> Self {
        Self {
            agent_agin: agent_agin.to_string(),
            max_entries: 100_000,
            max_snapshot_bytes: 50 * 1024 * 1024,
            auto_snapshot_enabled: true,
            snapshot_interval_ms: 300_000,
            retention_days: 90,
            total_entries: 0,
            total_snapshots: 0,
            last_snapshot_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryReport {
    pub total_entries: u32,
    pub by_type: HashMap<String, u32>,
    pub by_priority: HashMap<String, u32>,
    pub expired_entries: u32,
    pub total_snapshots: u32,
    pub active_snapshots: u32,
    pub total_size_bytes: u64,
    pub top_accessed: Vec<String>,
    pub oldest_entry: Option<DateTime<Utc>>,
    pub newest_entry: Option<DateTime<Utc>>,
}

pub struct MemoryManager {
    storage_path: PathBuf,
    entries: HashMap<String, MemoryEntry>,
    snapshots: Vec<MemorySnapshot>,
    profile: Option<MemoryProfile>,
    /// F3：可选 embedding provider。设了之后 store() 自动给 entry 生成向量；
    /// 没设则向量保持 None，recall_vector_similarity 退化为返回空（调用方走 keyword）。
    embedding_provider: Option<std::sync::Arc<dyn crate::embedding::EmbeddingProvider>>,
    /// WP-F.1：可选 pgvector 后端。
    ///
    /// 设了之后：
    /// - `store()` 同步写内存 + 异步写 PG（旁路，PG 失败不阻断）。
    /// - `recall_vector_similarity()` 优先走 PG ANN（要求 embedding_provider 已设，以生成 query 向量）；
    ///   PG 不可用时回落到内存向量搜索。
    ///
    /// 未设时保持原有纯内存行为，兼容老代码。
    ///
    /// 设计注：PgMemoryBackend 的方法是 async，MemoryManager 保持同步 API。
    /// 调用时用 tokio Handle（daemon 已在 tokio rt 中）或临时 Runtime（测试）执行异步操作。
    pg_backend: Option<std::sync::Arc<crate::pg_embedded::PgMemoryBackend>>,
    /// pg_backend 关联的 agent_id（按 agent 隔离存储）。
    pg_agent_id: String,
}

impl MemoryManager {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            entries: HashMap::new(),
            snapshots: Vec::new(),
            profile: None,
            embedding_provider: None,
            pg_backend: None,
            pg_agent_id: String::new(),
        }
    }

    /// F3：注入 embedding provider。设了之后 store() 会同步给 entry 生成 semantic_vector。
    /// 不调本方法则 memory 退化为 keyword-only 模式（兼容老行为）。
    pub fn set_embedding_provider(
        &mut self,
        provider: std::sync::Arc<dyn crate::embedding::EmbeddingProvider>,
    ) {
        self.embedding_provider = Some(provider);
    }

    pub fn has_embedding_provider(&self) -> bool {
        self.embedding_provider.is_some()
    }

    /// WP-F.1：注入 pgvector 后端。
    ///
    /// `agent_id`：按 agent 隔离，写入 memory_entries.agent_id 列。
    /// 不调本方法则保持纯内存行为（兼容老代码）。
    pub fn set_pg_backend(
        &mut self,
        backend: std::sync::Arc<crate::pg_embedded::PgMemoryBackend>,
        agent_id: impl Into<String>,
    ) {
        self.pg_backend = Some(backend);
        self.pg_agent_id = agent_id.into();
    }

    pub fn has_pg_backend(&self) -> bool {
        self.pg_backend.is_some()
    }

    /// D-4：取 pgvector 后端 Arc（供 capability_registry 向量检索复用）。
    /// None = 未接 PG（调用方降级子串检索）。
    pub fn pg_backend(&self) -> Option<&std::sync::Arc<crate::pg_embedded::PgMemoryBackend>> {
        self.pg_backend.as_ref()
    }

    /// D-4：取 embedding provider Arc（供 capability_registry 生成 query 向量）。
    /// None = 未配 embedding（调用方降级子串检索）。
    pub fn embedding_provider(
        &self,
    ) -> Option<&std::sync::Arc<dyn crate::embedding::EmbeddingProvider>> {
        self.embedding_provider.as_ref()
    }

    pub fn load_state(&mut self) -> Result<(), MemoryError> {
        let entries_file = self.storage_path.join("memory_entries.json");
        if entries_file.exists() {
            let data = std::fs::read_to_string(&entries_file)
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
            self.entries = serde_json::from_str(&data)
                .map_err(|e| MemoryError::Serialization(e.to_string()))?;
        }

        let snapshots_file = self.storage_path.join("memory_snapshots.json");
        if snapshots_file.exists() {
            let data = std::fs::read_to_string(&snapshots_file)
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
            self.snapshots = serde_json::from_str(&data)
                .map_err(|e| MemoryError::Serialization(e.to_string()))?;
        }

        let profile_file = self.storage_path.join("memory_profile.json");
        if profile_file.exists() {
            let data = std::fs::read_to_string(&profile_file)
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
            self.profile = Some(
                serde_json::from_str(&data)
                    .map_err(|e| MemoryError::Serialization(e.to_string()))?,
            );
        }

        Ok(())
    }

    pub fn save_state(&self) -> Result<(), MemoryError> {
        std::fs::create_dir_all(&self.storage_path)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let entries_data = serde_json::to_string_pretty(&self.entries)
            .map_err(|e| MemoryError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("memory_entries.json"), entries_data)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let snapshots_data = serde_json::to_string_pretty(&self.snapshots)
            .map_err(|e| MemoryError::Serialization(e.to_string()))?;
        std::fs::write(
            self.storage_path.join("memory_snapshots.json"),
            snapshots_data,
        )
        .map_err(|e| MemoryError::Storage(e.to_string()))?;

        if let Some(profile) = &self.profile {
            let profile_data = serde_json::to_string_pretty(profile)
                .map_err(|e| MemoryError::Serialization(e.to_string()))?;
            std::fs::write(self.storage_path.join("memory_profile.json"), profile_data)
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
        }

        Ok(())
    }

    pub fn init_profile(&mut self, agent_agin: &str) {
        self.profile = Some(MemoryProfile::new(agent_agin));
    }

    pub fn profile(&self) -> Option<&MemoryProfile> {
        self.profile.as_ref()
    }

    pub fn profile_mut(&mut self) -> Option<&mut MemoryProfile> {
        self.profile.as_mut()
    }

    pub async fn store(&mut self, mut entry: MemoryEntry) -> Result<String, MemoryError> {
        if let Some(profile) = &self.profile {
            if self.entries.len() >= profile.max_entries {
                return Err(MemoryError::MemoryFull(
                    self.entries.len(),
                    profile.max_entries,
                ));
            }
        }

        // F3：如果配了 embedding provider 且 entry 还没向量，自动生成。
        // embedding 失败不阻断 store（旁路功能），只在 metadata 留 error 标记。
        if entry.semantic_vector.is_none() {
            if let Some(provider) = &self.embedding_provider {
                let embed_input = if entry.key.trim().is_empty() {
                    entry.content.clone()
                } else {
                    format!("{} {}", entry.key, entry.content)
                };
                match provider.embed(&embed_input) {
                    Ok(vec) => {
                        entry.semantic_vector = Some(vec);
                        entry
                            .metadata
                            .insert("embedding_provider".to_string(), provider.name().to_string());
                        entry.metadata.insert(
                            "embedding_dim".to_string(),
                            provider.dimension().to_string(),
                        );
                    }
                    Err(error) => {
                        entry.metadata.insert(
                            "embedding_error".to_string(),
                            format!("{error}"),
                        );
                    }
                }
            }
        }

        let entry_id = entry.entry_id.clone();
        self.entries.insert(entry_id.clone(), entry.clone());

        if let Some(profile) = &mut self.profile {
            profile.total_entries += 1;
        }

        // WP-F.1：旁路写 pgvector 后端。PG 失败不阻断内存写（降级容忍）。
        if let Some(pg) = &self.pg_backend {
            let pg = pg.clone();
            let agent_id = self.pg_agent_id.clone();
            let entry_clone = entry.clone();
            let result = pg.store_entry(&agent_id, &entry_clone).await;
            if let Err(e) = result {
                tracing::warn!(
                    "pg_backend store_entry failed (falling back to in-memory only): {e}"
                );
            }
        }

        Ok(entry_id)
    }

    /// F3 + WP-F.1：基于 semantic vector 的 cosine similarity recall。
    ///
    /// 优先路径：若 `pg_backend` 已设，走 PG ANN（HNSW cosine）再按 min_similarity 过滤。
    /// 降级路径：pg_backend 未设或 PG 查询失败，回落到内存向量扫描（原有行为）。
    ///
    /// 返回 (entry_id, similarity) top_k，entry 无 semantic_vector 跳过。
    /// 调用方在结果空时 fallback 到 keyword recall（`recall(MemoryRecallQuery)`）。
    ///
    /// `min_similarity` 过滤低质量匹配，默认建议 0.3（hash-trick embedding 噪声较大，
    /// 真 LLM embedding 可以拉到 0.6+）。
    pub async fn recall_vector_similarity(
        &self,
        query: &str,
        top_k: usize,
        min_similarity: f32,
    ) -> Result<Vec<(String, f32)>, MemoryError> {
        let Some(provider) = self.embedding_provider.as_ref() else {
            return Ok(Vec::new()); // 没配 provider → 调用方 fallback keyword
        };
        let query_vec = provider.embed(query).map_err(|e| {
            MemoryError::InvalidSnapshot(format!("embed query failed: {e}"))
        })?;

        // WP-F.1：优先走 PG ANN。
        if let Some(pg) = &self.pg_backend {
            let pg = pg.clone();
            let agent_id = self.pg_agent_id.clone();
            let qv = query_vec.clone();
            match pg.recall_by_vector(&agent_id, &qv, top_k).await {
                Ok(mut scored) => {
                    scored.retain(|(_, sim)| *sim >= min_similarity);
                    return Ok(scored);
                }
                Err(e) => {
                    tracing::warn!(
                        "pg_backend recall_by_vector failed, falling back to in-memory: {e}"
                    );
                    // 继续走内存降级
                }
            }
        }

        // 内存降级路径（无 pg_backend 或 PG 失败）。
        let mut scored: Vec<(String, f32)> = self
            .entries
            .values()
            .filter(|e| !e.is_expired())
            .filter_map(|e| {
                e.semantic_vector
                    .as_ref()
                    .map(|v| (e.entry_id.clone(), crate::embedding::cosine_similarity(&query_vec, v)))
            })
            .filter(|(_, sim)| *sim >= min_similarity)
            .collect();
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(top_k.max(1));
        Ok(scored)
    }

    pub fn retrieve(&mut self, entry_id: &str) -> Result<&MemoryEntry, MemoryError> {
        let entry = self
            .entries
            .get_mut(entry_id)
            .ok_or_else(|| MemoryError::SnapshotNotFound(entry_id.to_string()))?;

        if entry.is_expired() {
            return Err(MemoryError::InvalidSnapshot("entry expired".to_string()));
        }

        entry.touch();
        Ok(entry)
    }

    pub fn search_by_key(&self, key: &str) -> Vec<&MemoryEntry> {
        self.entries
            .values()
            .filter(|e| e.key.contains(key) && !e.is_expired())
            .collect()
    }

    pub fn search_by_type(&self, memory_type: MemoryType) -> Vec<&MemoryEntry> {
        self.entries
            .values()
            .filter(|e| e.memory_type == memory_type && !e.is_expired())
            .collect()
    }

    pub fn search_by_tag(&self, tag: &str) -> Vec<&MemoryEntry> {
        self.entries
            .values()
            .filter(|e| e.tags.contains(&tag.to_string()) && !e.is_expired())
            .collect()
    }

    pub fn search_by_content(&self, query: &str) -> Vec<&MemoryEntry> {
        self.entries
            .values()
            .filter(|e| e.content.contains(query) && !e.is_expired())
            .collect()
    }

    pub async fn recall(&self, query: MemoryRecallQuery) -> Vec<MemoryRecallResult> {
        let mut results: Vec<_> = self
            .entries
            .values()
            .filter(|entry| query.include_expired || !entry.is_expired())
            .filter(|entry| {
                query
                    .memory_type
                    .map(|memory_type| entry.memory_type == memory_type)
                    .unwrap_or(true)
            })
            .filter(|entry| {
                query
                    .tags
                    .iter()
                    .all(|tag| entry.tags.iter().any(|item| item == tag))
            })
            .filter_map(|entry| {
                let weight = entry.weight_state(&query.query, &query.scenarios);
                if query
                    .min_weight
                    .map(|min_weight| weight.final_score < min_weight)
                    .unwrap_or(false)
                {
                    return None;
                }
                if !query.query.trim().is_empty()
                    && weight.activation == 0.0
                    && weight.context_score == 0.0
                {
                    return None;
                }
                Some(MemoryRecallResult {
                    entry_id: entry.entry_id.clone(),
                    memory_type: entry.memory_type,
                    key: entry.key.clone(),
                    content: entry.content.clone(),
                    tags: entry.tags.clone(),
                    source: entry.source.clone(),
                    evidence_refs: entry
                        .metadata
                        .get("evidence_refs")
                        .map(|refs| {
                            refs.split(',')
                                .filter(|item| !item.trim().is_empty())
                                .map(|item| item.trim().to_string())
                                .collect()
                        })
                        .unwrap_or_default(),
                    metadata: entry.metadata.clone(),
                    weight,
                })
            })
            .collect();

        results.sort_by(|left, right| right.weight.final_score.total_cmp(&left.weight.final_score));
        results.truncate(query.limit.max(1));
        results
    }

    pub fn delete(&mut self, entry_id: &str) -> Result<MemoryEntry, MemoryError> {
        self.entries
            .remove(entry_id)
            .ok_or_else(|| MemoryError::SnapshotNotFound(entry_id.to_string()))
    }

    pub fn create_snapshot(&mut self, label: &str) -> Result<String, MemoryError> {
        self.create_snapshot_with_reason(label, "manual")
    }

    pub fn create_snapshot_with_reason(
        &mut self,
        label: &str,
        reason: &str,
    ) -> Result<String, MemoryError> {
        let agin = self
            .profile
            .as_ref()
            .map(|p| p.agent_agin.clone())
            .unwrap_or_default();

        let active_entries: Vec<MemoryEntry> = self
            .entries
            .values()
            .filter(|e| !e.is_expired())
            .cloned()
            .collect();

        let snapshot = MemorySnapshot::new_with_context(
            &agin,
            active_entries,
            label,
            reason,
            self.profile.clone(),
        );

        if let Some(profile) = &self.profile {
            if snapshot.size_bytes > profile.max_snapshot_bytes {
                return Err(MemoryError::InvalidSnapshot(format!(
                    "snapshot too large: {} bytes, limit {}",
                    snapshot.size_bytes, profile.max_snapshot_bytes
                )));
            }
        }

        let snapshot_id = snapshot.snapshot_id.clone();
        self.snapshots.push(snapshot);

        if let Some(profile) = &mut self.profile {
            profile.total_snapshots += 1;
            profile.last_snapshot_at = Some(Utc::now());
        }

        Ok(snapshot_id)
    }

    pub async fn consolidate_working_memory(
        &mut self,
        entry_id: &str,
        target_type: MemoryType,
        task_id: &str,
        skill_id: Option<&str>,
        command_id: Option<&str>,
        evidence_refs: Vec<String>,
    ) -> Result<String, MemoryError> {
        if target_type == MemoryType::Working {
            return Err(MemoryError::InvalidSnapshot(
                "working memory consolidation target cannot be working".to_string(),
            ));
        }
        let source = self
            .entries
            .get(entry_id)
            .cloned()
            .ok_or_else(|| MemoryError::SnapshotNotFound(entry_id.to_string()))?;
        if source.memory_type != MemoryType::Working {
            return Err(MemoryError::InvalidSnapshot(
                "only working memory can be consolidated".to_string(),
            ));
        }
        let mut entry = MemoryEntry::new(target_type, &source.key, &source.content, &source.source)
            .with_priority(source.priority);
        entry.tags = source.tags.clone();
        if !entry.tags.iter().any(|tag| tag == "consolidated") {
            entry.tags.push("consolidated".to_string());
        }
        entry.metadata = source.metadata.clone();
        entry.metadata.insert(
            "consolidated_from_entry_id".to_string(),
            source.entry_id.clone(),
        );
        entry
            .metadata
            .insert("task_id".to_string(), task_id.to_string());
        if let Some(skill_id) = skill_id {
            entry
                .metadata
                .insert("skill_id".to_string(), skill_id.to_string());
        }
        if let Some(command_id) = command_id {
            entry
                .metadata
                .insert("command_id".to_string(), command_id.to_string());
        }
        entry
            .metadata
            .insert("evidence_refs".to_string(), evidence_refs.join(","));
        self.store(entry).await
    }

    pub fn restore_snapshot(&mut self, snapshot_id: &str) -> Result<u32, MemoryError> {
        let snapshot = self
            .snapshots
            .iter_mut()
            .find(|s| s.snapshot_id == snapshot_id)
            .ok_or_else(|| MemoryError::SnapshotNotFound(snapshot_id.to_string()))?;

        if snapshot.status != SnapshotStatus::Active && snapshot.status != SnapshotStatus::Archived
        {
            return Err(MemoryError::InvalidSnapshot(format!(
                "snapshot status {:?} cannot be restored",
                snapshot.status
            )));
        }

        let mut restored_count = 0u32;
        for entry in &snapshot.entries {
            if !self.entries.contains_key(&entry.entry_id) {
                self.entries.insert(entry.entry_id.clone(), entry.clone());
                restored_count += 1;
            }
        }

        snapshot.mark_restored();
        Ok(restored_count)
    }

    pub fn list_snapshots(&self) -> &[MemorySnapshot] {
        &self.snapshots
    }

    pub fn get_snapshot(&self, snapshot_id: &str) -> Option<&MemorySnapshot> {
        self.snapshots.iter().find(|s| s.snapshot_id == snapshot_id)
    }

    pub fn delete_snapshot(&mut self, snapshot_id: &str) -> Result<(), MemoryError> {
        let idx = self
            .snapshots
            .iter()
            .position(|s| s.snapshot_id == snapshot_id)
            .ok_or_else(|| MemoryError::SnapshotNotFound(snapshot_id.to_string()))?;
        self.snapshots.remove(idx);
        Ok(())
    }

    pub fn compact(&mut self) -> u32 {
        let before = self.entries.len();
        self.entries.retain(|_, e| !e.is_expired());
        (before - self.entries.len()) as u32
    }

    pub fn clean_expired(&mut self) -> u32 {
        self.compact()
    }

    pub fn generate_report(&self) -> MemoryReport {
        let mut by_type: HashMap<String, u32> = HashMap::new();
        let mut by_priority: HashMap<String, u32> = HashMap::new();
        let mut expired = 0u32;
        let mut total_size = 0u64;

        for entry in self.entries.values() {
            *by_type
                .entry(format!("{:?}", entry.memory_type).to_lowercase())
                .or_insert(0) += 1;
            *by_priority
                .entry(format!("{:?}", entry.priority).to_lowercase())
                .or_insert(0) += 1;
            total_size += entry.content.len() as u64;
            if entry.is_expired() {
                expired += 1;
            }
        }

        let mut entries: Vec<&MemoryEntry> = self.entries.values().collect();
        entries.sort_by(|a, b| b.access_count.cmp(&a.access_count));
        let top_accessed: Vec<String> = entries
            .iter()
            .take(10)
            .map(|e| format!("{} ({}x)", e.key, e.access_count))
            .collect();

        let oldest_entry = self.entries.values().map(|e| e.created_at).min();
        let newest_entry = self.entries.values().map(|e| e.created_at).max();

        MemoryReport {
            total_entries: self.entries.len() as u32,
            by_type,
            by_priority,
            expired_entries: expired,
            total_snapshots: self.snapshots.len() as u32,
            active_snapshots: self
                .snapshots
                .iter()
                .filter(|s| s.status == SnapshotStatus::Active)
                .count() as u32,
            total_size_bytes: total_size,
            top_accessed,
            oldest_entry,
            newest_entry,
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = &MemoryEntry> {
        self.entries.values()
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile;
    #[allow(unused_imports)]
    use sqlx;
    #[allow(unused_imports)]
    use uuid;

    #[test]
    fn test_memory_entry_creation() {
        let entry = MemoryEntry::new(MemoryType::Episodic, "task.result", "completed", "agent-1");
        assert_eq!(entry.key, "task.result");
        assert_eq!(entry.memory_type, MemoryType::Episodic);
        assert_eq!(entry.content, "completed");
        assert_eq!(entry.access_count, 0);
    }

    #[test]
    fn test_memory_entry_builder() {
        let entry = MemoryEntry::new(MemoryType::Semantic, "knowledge", "rust is fast", "agent-1")
            .with_priority(MemoryPriority::High)
            .with_tags(vec!["rust", "performance"])
            .with_expiry(3600)
            .with_metadata("source", "docs");

        assert_eq!(entry.priority, MemoryPriority::High);
        assert_eq!(entry.tags.len(), 2);
        assert!(entry.expires_at.is_some());
        assert_eq!(entry.metadata.get("source"), Some(&"docs".to_string()));
    }

    #[test]
    fn test_memory_entry_touch() {
        let mut entry = MemoryEntry::new(MemoryType::Working, "temp", "data", "agent");
        assert_eq!(entry.access_count, 0);
        entry.touch();
        assert_eq!(entry.access_count, 1);
        entry.touch();
        assert_eq!(entry.access_count, 2);
    }

    #[test]
    fn test_memory_entry_relevance() {
        let critical = MemoryEntry::new(MemoryType::LongTerm, "key", "val", "src")
            .with_priority(MemoryPriority::Critical);
        let low = MemoryEntry::new(MemoryType::Working, "key", "val", "src")
            .with_priority(MemoryPriority::Low);
        assert!(critical.relevance_score() > low.relevance_score());
    }

    #[tokio::test]
    async fn test_weighted_recall_orders_by_protocol_weight_and_filters_expired() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agin-memory");

        mgr.store(
            MemoryEntry::new(
                MemoryType::Semantic,
                "hardware.safe_state",
                "PLC actuator must enter offline safe state before restart",
                "test",
            )
            .with_priority(MemoryPriority::Critical)
            .with_tags(vec!["plc", "safety"])
            .with_metadata("importance", "0.95")
            .with_metadata("scenario", "plc restart"),
        )
        .await
        .unwrap();
        mgr.store(
            MemoryEntry::new(
                MemoryType::Working,
                "scratch.note",
                "temporary unrelated scratchpad",
                "test",
            )
            .with_priority(MemoryPriority::Low)
            .with_expiry(0),
        )
        .await
        .unwrap();

        let results = mgr.recall(
            MemoryRecallQuery::new("offline safe state")
                .with_limit(5)
                .with_scenarios(vec!["plc restart"])
                .with_tags(vec!["safety"]),
        )
        .await;

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "hardware.safe_state");
        assert!(results[0].weight.final_score > 0.7);
        assert!(results[0].weight.importance >= 0.95);
    }

    #[tokio::test]
    async fn test_working_memory_consolidates_with_task_skill_command_and_evidence_refs() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agin-memory");

        let working_id = mgr
            .store(
                MemoryEntry::new(
                    MemoryType::Working,
                    "runtime.observation",
                    "diagnostic command succeeded after capability policy check",
                    "runtime",
                )
                .with_priority(MemoryPriority::High),
            )
            .await
            .unwrap();

        let consolidated_id = mgr
            .consolidate_working_memory(
                &working_id,
                MemoryType::Procedural,
                "task-123",
                Some("skill-diagnostic"),
                Some("cmd-123"),
                vec!["receipt-123".to_string(), "policy-123".to_string()],
            )
            .await
            .unwrap();
        let consolidated = mgr.retrieve(&consolidated_id).unwrap();

        assert_eq!(consolidated.memory_type, MemoryType::Procedural);
        assert_eq!(
            consolidated.metadata.get("consolidated_from_entry_id"),
            Some(&working_id)
        );
        assert_eq!(
            consolidated.metadata.get("task_id"),
            Some(&"task-123".to_string())
        );
        assert_eq!(
            consolidated.metadata.get("skill_id"),
            Some(&"skill-diagnostic".to_string())
        );
        assert_eq!(
            consolidated.metadata.get("evidence_refs"),
            Some(&"receipt-123,policy-123".to_string())
        );
    }

    #[tokio::test]
    async fn test_snapshot_preserves_profile_reason_and_weight_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agin-memory");
        mgr.store(
            MemoryEntry::new(
                MemoryType::Semantic,
                "safe.boot",
                "secure boot required",
                "test",
            )
            .with_priority(MemoryPriority::High)
            .with_metadata("importance", "0.8"),
        )
        .await
        .unwrap();

        let snap_id = mgr
            .create_snapshot_with_reason("pre-runtime", "runtime_start")
            .unwrap();
        let snapshot = mgr.get_snapshot(&snap_id).unwrap();

        assert_eq!(snapshot.reason, "runtime_start");
        assert!(snapshot.profile.is_some());
        assert_eq!(snapshot.weights.len(), 1);
        assert!(snapshot
            .weights
            .values()
            .all(|weight| weight.final_score > 0.0));
    }

    #[tokio::test]
    async fn test_store_and_retrieve() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let entry = MemoryEntry::new(MemoryType::Episodic, "task.1", "result data", "agent-1");
        let id = mgr.store(entry).await.unwrap();

        let retrieved = mgr.retrieve(&id).unwrap();
        assert_eq!(retrieved.key, "task.1");
        assert_eq!(retrieved.access_count, 1);
    }

    #[tokio::test]
    async fn test_memory_full() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.profile_mut().unwrap().max_entries = 2;

        mgr.store(MemoryEntry::new(MemoryType::Episodic, "k1", "v1", "s"))
            .await
            .unwrap();
        mgr.store(MemoryEntry::new(MemoryType::Episodic, "k2", "v2", "s"))
            .await
            .unwrap();

        let result = mgr.store(MemoryEntry::new(MemoryType::Episodic, "k3", "v3", "s")).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_search_by_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.store(MemoryEntry::new(
            MemoryType::Semantic,
            "rust.basics",
            "data1",
            "s",
        ))
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(
            MemoryType::Semantic,
            "rust.advanced",
            "data2",
            "s",
        ))
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "task.result",
            "data3",
            "s",
        ))
        .await
        .unwrap();

        let results = mgr.search_by_key("rust");
        assert_eq!(results.len(), 2);
    }

    #[tokio::test]
    async fn test_search_by_type() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.store(MemoryEntry::new(MemoryType::Semantic, "k1", "v1", "s"))
            .await
            .unwrap();
        mgr.store(MemoryEntry::new(MemoryType::Episodic, "k2", "v2", "s"))
            .await
            .unwrap();
        mgr.store(MemoryEntry::new(MemoryType::Semantic, "k3", "v3", "s"))
            .await
            .unwrap();

        let results = mgr.search_by_type(MemoryType::Semantic);
        assert_eq!(results.len(), 2);
    }

    #[tokio::test]
    async fn test_search_by_tag() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.store(
            MemoryEntry::new(MemoryType::Semantic, "k1", "v1", "s").with_tags(vec!["important"]),
        )
        .await
        .unwrap();
        mgr.store(
            MemoryEntry::new(MemoryType::Semantic, "k2", "v2", "s").with_tags(vec!["trivial"]),
        )
        .await
        .unwrap();

        let results = mgr.search_by_tag("important");
        assert_eq!(results.len(), 1);
    }

    #[tokio::test]
    async fn test_search_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.store(MemoryEntry::new(
            MemoryType::Semantic,
            "k1",
            "rust is fast",
            "s",
        ))
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(
            MemoryType::Semantic,
            "k2",
            "python is easy",
            "s",
        ))
        .await
        .unwrap();

        let results = mgr.search_by_content("rust");
        assert_eq!(results.len(), 1);
    }

    #[tokio::test]
    async fn test_create_and_restore_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let id1 = mgr
            .store(MemoryEntry::new(MemoryType::Episodic, "k1", "v1", "s"))
            .await
            .unwrap();
        let id2 = mgr
            .store(MemoryEntry::new(MemoryType::Semantic, "k2", "v2", "s"))
            .await
            .unwrap();

        let snap_id = mgr.create_snapshot("pre-upgrade").unwrap();
        assert_eq!(mgr.list_snapshots().len(), 1);

        mgr.delete(&id1).ok();
        mgr.delete(&id2).ok();
        assert_eq!(mgr.entry_count(), 0);

        let restored = mgr.restore_snapshot(&snap_id).unwrap();
        assert_eq!(restored, 2);
        assert_eq!(mgr.entry_count(), 2);
    }

    #[tokio::test]
    async fn test_compact() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.store(MemoryEntry::new(MemoryType::Working, "k1", "v1", "s").with_expiry(0))
            .await
            .unwrap();
        mgr.store(MemoryEntry::new(MemoryType::Semantic, "k2", "v2", "s"))
            .await
            .unwrap();

        let cleaned = mgr.compact();
        assert_eq!(cleaned, 1);
        assert_eq!(mgr.entry_count(), 1);
    }

    #[test]
    fn test_delete_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        let snap_id = mgr.create_snapshot("test").unwrap();
        mgr.delete_snapshot(&snap_id).unwrap();
        assert!(mgr.list_snapshots().is_empty());
    }

    #[tokio::test]
    async fn test_generate_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");

        mgr.store(
            MemoryEntry::new(MemoryType::Semantic, "k1", "v1", "s")
                .with_priority(MemoryPriority::High),
        )
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(MemoryType::Episodic, "k2", "v2", "s"))
            .await
            .unwrap();

        let report = mgr.generate_report();
        assert_eq!(report.total_entries, 2);
        assert!(report.by_type.contains_key("semantic"));
        assert!(report.by_priority.contains_key("high"));
    }

    #[tokio::test]
    async fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.store(MemoryEntry::new(MemoryType::Semantic, "k1", "v1", "s"))
            .await
            .unwrap();
        mgr.create_snapshot("test").unwrap();
        mgr.save_state().unwrap();

        let mut mgr2 = MemoryManager::new(dir.path().to_path_buf());
        mgr2.load_state().unwrap();
        assert_eq!(mgr2.entry_count(), 1);
        assert_eq!(mgr2.list_snapshots().len(), 1);
        assert!(mgr2.profile().is_some());
    }

    // ── F3 向量检索集成测试 ───────────────────────────────────────────

    fn make_mgr_with_embedding(dir: &tempfile::TempDir) -> MemoryManager {
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agin-test");
        mgr.set_embedding_provider(std::sync::Arc::new(
            crate::embedding::LocalDeterministicEmbedding::default(),
        ));
        mgr
    }

    #[tokio::test]
    async fn f3_store_auto_generates_semantic_vector_when_provider_set() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = make_mgr_with_embedding(&dir);
        let entry = MemoryEntry::new(
            MemoryType::Episodic,
            "deploy_nginx",
            "deploy nginx server on host alpha",
            "test",
        );
        let id = mgr.store(entry).await.unwrap();

        let stored = mgr.entries.get(&id).unwrap();
        assert!(stored.semantic_vector.is_some());
        assert_eq!(
            stored.semantic_vector.as_ref().unwrap().len(),
            crate::embedding::DEFAULT_EMBEDDING_DIM
        );
        assert_eq!(
            stored.metadata.get("embedding_provider").map(|s| s.as_str()),
            Some("local_deterministic_hashtrick")
        );
    }

    #[tokio::test]
    async fn f3_store_without_provider_leaves_semantic_vector_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agin-test");
        // 不调 set_embedding_provider
        let id = mgr
            .store(MemoryEntry::new(
                MemoryType::Episodic,
                "k",
                "content",
                "src",
            ))
            .await
            .unwrap();
        assert!(mgr.entries.get(&id).unwrap().semantic_vector.is_none());
    }

    #[tokio::test]
    async fn f3_recall_vector_similarity_finds_semantically_related() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = make_mgr_with_embedding(&dir);
        // 3 个 entry，主题不同
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "deploy_nginx_a",
            "deploy nginx server on host alpha",
            "test",
        ))
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "install_postgres",
            "install postgres database with auth",
            "test",
        ))
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "buy_groceries",
            "milk bread butter eggs",
            "test",
        ))
        .await
        .unwrap();

        let results = mgr
            .recall_vector_similarity("deploy nginx config", 3, 0.0)
            .await
            .unwrap();
        assert!(!results.is_empty());
        // 第一个匹配必须含 nginx
        let top_entry = mgr.entries.get(&results[0].0).unwrap();
        assert!(
            top_entry.content.contains("nginx"),
            "top match should mention nginx, got: {}",
            top_entry.content
        );
    }

    #[tokio::test]
    async fn f3_recall_vector_returns_empty_when_no_provider() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = MemoryManager::new(dir.path().to_path_buf());
        mgr.init_profile("agin-test");
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "k",
            "any content",
            "test",
        ))
        .await
        .unwrap();

        // 没配 provider → 返回空让调用方走 keyword fallback
        let results = mgr.recall_vector_similarity("anything", 3, 0.0).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn f3_recall_vector_filters_below_min_similarity_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = make_mgr_with_embedding(&dir);
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "k1",
            "completely unrelated topic about cooking",
            "test",
        ))
        .await
        .unwrap();

        // 极高阈值（hash-trick 噪声大，不可能命中）→ 返回空
        let results = mgr
            .recall_vector_similarity("deploy nginx config", 5, 0.99)
            .await
            .unwrap();
        assert!(
            results.is_empty(),
            "high threshold should filter all noise matches"
        );
    }

    #[tokio::test]
    async fn f3_recall_vector_persists_through_save_load_cycle() {
        let dir = tempfile::tempdir().unwrap();
        let id = {
            let mut mgr = make_mgr_with_embedding(&dir);
            let id = mgr
                .store(MemoryEntry::new(
                    MemoryType::Episodic,
                    "persist_test",
                    "deploy nginx server persistence test",
                    "test",
                ))
                .await
                .unwrap();
            mgr.save_state().unwrap();
            id
        };

        // 重新加载，vector 应保留
        let mut mgr2 = MemoryManager::new(dir.path().to_path_buf());
        mgr2.load_state().unwrap();
        let loaded = mgr2.entries.get(&id).unwrap();
        assert!(loaded.semantic_vector.is_some());
        assert_eq!(
            loaded.semantic_vector.as_ref().unwrap().len(),
            crate::embedding::DEFAULT_EMBEDDING_DIM
        );
    }

    // ── WP-F.1 pgvector 后端集成测试 ────────────────────────────────────────────
    // 运行方式：DATABASE_URL=postgres://postgres:wpftest@127.0.0.1:15433/agentx_mem \
    //            cargo test -p product-agentx memory::tests::wpf1 --ignored

    /// 测试辅助：创建连接 pg_backend 的 MemoryManager（dim=384，LocalDeterministicEmbedding）。
    async fn make_pg_manager(url: &str, agent_id: &str) -> MemoryManager {
        use std::sync::Arc;
        let backend = crate::pg_embedded::PgMemoryBackend::connect_external(url)
            .await
            .expect("connect failed");
        backend.ensure_schema(384).await.expect("ensure_schema failed");
        // 清理该 agent 的旧数据，确保测试隔离
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(agent_id)
            .execute(backend.pool())
            .await
            .unwrap();
        let backend_arc = Arc::new(backend);
        let dir = tempfile::tempdir().unwrap();
        let dir_path = dir.path().to_path_buf();
        // keep `dir` alive so the temp directory persists for the test duration
        let mut mgr = MemoryManager::new(dir_path);
        mgr.init_profile(agent_id);
        mgr.set_embedding_provider(Arc::new(
            crate::embedding::LocalDeterministicEmbedding::default(),
        ));
        mgr.set_pg_backend(backend_arc, agent_id);
        mgr
    }

    /// WP-F.1 集成测试：PG 写入 + ANN 检索。
    ///
    /// 直接调用 PgMemoryBackend async 方法，绕开 MemoryManager 的同步包装层，
    /// 避免在 async 测试 runtime 里嵌套 block_on（会死锁）。
    /// MemoryManager.store() 在生产中从同步 daemon 线程调用，不存在此问题。
    ///
    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore；
    /// 设了则真连真测。
    #[tokio::test]
    async fn wpf1_store_writes_to_pg_and_recall_vector_uses_pg_ann() {
        use std::sync::Arc;
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[wpf1_store_writes_to_pg_and_recall_vector_uses_pg_ann] DATABASE_URL not set — skipping pgvector integration test");
                return;
            }
        };
        let agent_id = format!("wpf1-{}", uuid::Uuid::new_v4());
        let backend = Arc::new(
            crate::pg_embedded::PgMemoryBackend::connect_external(&url)
                .await
                .expect("connect"),
        );
        backend.ensure_schema(384).await.expect("schema");
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&agent_id)
            .execute(backend.pool())
            .await
            .unwrap();

        // 直接写入 PG（embedding 由 LocalDeterministicEmbedding 在 entry 层预生成）
        let provider = crate::embedding::LocalDeterministicEmbedding::default();
        let entries = [
            ("deploy_nginx", "deploy nginx server on host alpha"),
            ("install_postgres", "install postgres database with auth"),
            ("buy_groceries", "milk bread butter eggs"),
        ];
        let mut stored_entries = Vec::new();
        for (key, content) in &entries {
            let embed = provider.embed(&format!("{key} {content}")).unwrap();
            let mut e = MemoryEntry::new(MemoryType::Episodic, key, content, "test");
            e.semantic_vector = Some(embed);
            backend.store_entry(&agent_id, &e).await.expect("store_entry");
            stored_entries.push(e);
        }

        // ANN 检索
        use crate::embedding::EmbeddingProvider;
        let query_vec = provider.embed("deploy nginx config").unwrap();
        let results = backend
            .recall_by_vector(&agent_id, &query_vec, 3)
            .await
            .expect("recall_by_vector");

        assert!(!results.is_empty(), "PG ANN should return results");
        // 找 top 结果对应的 key
        let top_entry_id = &results[0].0;
        let top_entry = stored_entries
            .iter()
            .find(|e| &format!("mem-{}", e.entry_id.trim_start_matches("mem-")) == top_entry_id
                || &e.entry_id == top_entry_id)
            .map(|e| e.key.as_str());
        assert_eq!(
            top_entry,
            Some("deploy_nginx"),
            "top PG ANN result should be nginx entry, got {:?} (results: {:?})",
            top_entry,
            results
        );

        // 清理
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&agent_id)
            .execute(backend.pool())
            .await
            .unwrap();
    }

    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore；
    /// 设了则真连真测两个 agent 隔离。
    #[tokio::test]
    async fn wpf1_pg_backend_agent_isolation() {
        use std::sync::Arc;
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[wpf1_pg_backend_agent_isolation] DATABASE_URL not set — skipping pgvector integration test");
                return;
            }
        };
        let agent_a = format!("agent-a-{}", uuid::Uuid::new_v4());
        let agent_b = format!("agent-b-{}", uuid::Uuid::new_v4());

        let backend = Arc::new(
            crate::pg_embedded::PgMemoryBackend::connect_external(&url)
                .await
                .expect("connect"),
        );
        backend.ensure_schema(384).await.expect("schema");
        // 清理两个 agent 的旧数据
        for id in [&agent_a, &agent_b] {
            sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
                .bind(id)
                .execute(backend.pool())
                .await
                .unwrap();
        }

        let provider = crate::embedding::LocalDeterministicEmbedding::default();
        use crate::embedding::EmbeddingProvider;

        // 写 agent_a 的记忆
        let embed_a = provider.embed("agent_a_secret only agent a knows this").unwrap();
        let mut entry_a = MemoryEntry::new(MemoryType::Episodic, "agent_a_secret", "only agent a knows this", "a");
        entry_a.semantic_vector = Some(embed_a);
        backend.store_entry(&agent_a, &entry_a).await.unwrap();

        // 写 agent_b 的记忆
        let embed_b = provider.embed("agent_b_task agent b has a different task").unwrap();
        let mut entry_b = MemoryEntry::new(MemoryType::Episodic, "agent_b_task", "agent b has a different task", "b");
        entry_b.semantic_vector = Some(embed_b);
        backend.store_entry(&agent_b, &entry_b).await.unwrap();

        // agent_a 查询不应返回 agent_b 的记忆
        let query_vec = provider.embed("agent task").unwrap();
        let results_a = backend.recall_by_vector(&agent_a, &query_vec, 10).await.unwrap();
        let entry_b_id = format!("mem-{}", entry_b.entry_id.trim_start_matches("mem-"));
        for (id, _) in &results_a {
            assert_ne!(
                id, &entry_b_id,
                "agent isolation violated: agent_b entry {entry_b_id} found in agent_a recall"
            );
        }

        // 清理
        for id in [&agent_a, &agent_b] {
            sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
                .bind(id)
                .execute(backend.pool())
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn f3_chinese_query_recalls_chinese_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = make_mgr_with_embedding(&dir);
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "deploy_zh",
            "部署 nginx 服务器到生产环境",
            "test",
        ))
        .await
        .unwrap();
        mgr.store(MemoryEntry::new(
            MemoryType::Episodic,
            "groceries_zh",
            "买菜买水果做饭吃饭",
            "test",
        ))
        .await
        .unwrap();

        let results = mgr
            .recall_vector_similarity("部署服务器配置", 2, 0.0)
            .await
            .unwrap();
        assert!(!results.is_empty());
        let top = mgr.entries.get(&results[0].0).unwrap();
        assert!(
            top.content.contains("部署"),
            "中文 query 应召回中文部署记忆，got: {}",
            top.content
        );
    }

    // ── T3-1 隔离键 principal_id 格式断言 ────────────────────────────────────────
    //
    // 设计依据：AGENT_IDENTITY_SYSTEM_DESIGN_2026_05_31.md §3
    //   principal_id = `<type>:<uuid>` — agent 类型前缀必须是 `agent:`。
    //   memory_entries.agent_id 列存储的是 principal_id，不得是裸 UUID 或 AGIN 原串。
    //
    // 本测试证明：
    //   1. 以 `agent:<uuid>` 格式的 principal_id 写入 memory_entries 后，
    //      数据库中 agent_id 列的值带有 `agent:` 前缀（非裸 UUID）。
    //   2. recall_by_vector 隔离正常：相同 principal_id 能检索到自己的条目（非空）。
    //   3. 不同 principal_id 互不干扰（其他 agent 的 recall 返回空）。
    //
    // DATABASE_URL 未设时优雅跳过。
    #[tokio::test]
    async fn t3_1_memory_isolation_key_is_principal_id_namespace() {
        use crate::embedding::EmbeddingProvider as _;
        use std::sync::Arc;

        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[t3_1] DATABASE_URL not set — skipping pgvector T3-1 test");
                return;
            }
        };

        let backend = Arc::new(
            crate::pg_embedded::PgMemoryBackend::connect_external(&url)
                .await
                .expect("connect_external failed"),
        );
        backend.ensure_schema(384).await.expect("ensure_schema");

        // principal_id 格式：agent:<uuid>（§3 命名空间）
        let raw_uuid = uuid::Uuid::new_v4().to_string();
        let principal_id = format!("agent:{}", raw_uuid);

        // 清理旧数据（按 principal_id 隔离）
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&principal_id)
            .execute(backend.pool())
            .await
            .unwrap();

        let provider = crate::embedding::LocalDeterministicEmbedding::default();
        let key = format!("t3-1-key-{}", raw_uuid);
        let content = "T3-1 principal_id 格式验证条目";
        let embed = provider.embed(&format!("{key} {content}")).unwrap();
        let mut entry = MemoryEntry::new(MemoryType::Episodic, &key, content, "t3-1");
        entry.semantic_vector = Some(embed);

        // 用 principal_id 写入
        backend
            .store_entry(&principal_id, &entry)
            .await
            .expect("store_entry with principal_id failed");

        // 断言 1: DB 中 agent_id 列必须以 "agent:" 开头（非裸 UUID）
        let row: (String,) = sqlx::query_as(
            "SELECT agent_id FROM memory_entries WHERE agent_id = $1 AND key = $2",
        )
        .bind(&principal_id)
        .bind(&key)
        .fetch_one(backend.pool())
        .await
        .expect("entry not found in DB — agent_id column lookup failed");

        let stored_agent_id = &row.0;
        assert!(
            stored_agent_id.starts_with("agent:"),
            "T3-1: memory_entries.agent_id 必须是 agent:<uuid> 格式，got: {stored_agent_id}"
        );
        assert_eq!(
            stored_agent_id, &principal_id,
            "T3-1: 存储的 agent_id 必须与写入时的 principal_id 完全一致"
        );
        // 裸 UUID 不等于 principal_id（有前缀）
        assert_ne!(
            stored_agent_id.as_str(), raw_uuid.as_str(),
            "T3-1: agent_id 列不得是裸 UUID（缺少 agent: 前缀）"
        );

        // 断言 2: 向量检索能用同一 principal_id 找回自己的条目（结果非空）
        // recall_by_vector 返回 Vec<(entry_id_str, similarity)>
        let query_vec = provider.embed("principal_id 格式 recall 验证").unwrap();
        let recalled = backend
            .recall_by_vector(&principal_id, &query_vec, 5)
            .await
            .expect("recall_by_vector failed");
        assert!(
            !recalled.is_empty(),
            "T3-1: recall_by_vector 用 principal_id 隔离键应能找到写入的条目（结果非空）"
        );

        // 断言 3: 不同 principal_id 互不干扰（另一 agent 的 recall 返回空）
        let other_principal = format!("agent:{}", uuid::Uuid::new_v4());
        let recalled_other = backend
            .recall_by_vector(&other_principal, &query_vec, 5)
            .await
            .expect("recall_by_vector other failed");
        assert!(
            recalled_other.is_empty(),
            "T3-1: 不同 principal_id 的 recall 不应返回对方的条目（agent 隔离失效），\
             other_principal={other_principal} got {} result(s)",
            recalled_other.len()
        );

        // 清理
        sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
            .bind(&principal_id)
            .execute(backend.pool())
            .await
            .unwrap();
    }
}
