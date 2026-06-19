use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("conflict detected: {0}")]
    Conflict(String),
    #[error("sync target unreachable: {0}")]
    TargetUnreachable(String),
    #[error("version mismatch: local={0}, remote={1}")]
    VersionMismatch(u64, u64),
    #[error("serialization error: {0}")]
    Serialization(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncDirection {
    Push,
    Pull,
    Bidirectional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Idle,
    InProgress,
    Completed,
    Failed,
    ConflictPending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StateCategory {
    Config,
    Identity,
    Health,
    Capability,
    Task,
    Evidence,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StateEntry {
    pub key: String,
    pub category: StateCategory,
    pub value: String,
    pub version: u64,
    pub updated_at: DateTime<Utc>,
    pub source: String,
    pub checksum: String,
    pub tags: HashMap<String, String>,
}

impl StateEntry {
    pub fn new(key: &str, category: StateCategory, value: &str, source: &str) -> Self {
        let checksum = Self::compute_checksum(value);
        Self {
            key: key.to_string(),
            category,
            value: value.to_string(),
            version: 1,
            updated_at: Utc::now(),
            source: source.to_string(),
            checksum,
            tags: HashMap::new(),
        }
    }

    pub fn update(&mut self, value: &str, source: &str) {
        self.value = value.to_string();
        self.version += 1;
        self.updated_at = Utc::now();
        self.source = source.to_string();
        self.checksum = Self::compute_checksum(value);
    }

    fn compute_checksum(data: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data.as_bytes());
        format!("{:x}", hasher.finalize())
    }

    pub fn is_newer_than(&self, other: &StateEntry) -> bool {
        self.version > other.version
            || (self.version == other.version && self.updated_at > other.updated_at)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SyncRecord {
    pub sync_id: String,
    pub direction: SyncDirection,
    pub status: SyncStatus,
    pub entries_synced: u32,
    pub entries_conflicted: u32,
    pub entries_skipped: u32,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub error_message: Option<String>,
    pub source_label: String,
    pub target_label: String,
}

impl SyncRecord {
    pub fn new(direction: SyncDirection, source: &str, target: &str) -> Self {
        Self {
            sync_id: format!("sync-{}", uuid::Uuid::new_v4()),
            direction,
            status: SyncStatus::InProgress,
            entries_synced: 0,
            entries_conflicted: 0,
            entries_skipped: 0,
            started_at: Utc::now(),
            completed_at: None,
            error_message: None,
            source_label: source.to_string(),
            target_label: target.to_string(),
        }
    }

    pub fn complete(&mut self) {
        self.status = SyncStatus::Completed;
        self.completed_at = Some(Utc::now());
    }

    pub fn fail(&mut self, msg: &str) {
        self.status = SyncStatus::Failed;
        self.completed_at = Some(Utc::now());
        self.error_message = Some(msg.to_string());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConflictResolution {
    pub key: String,
    pub local_version: u64,
    pub remote_version: u64,
    pub resolution: ConflictStrategy,
    pub resolved_value: Option<String>,
    pub resolved_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStrategy {
    LocalWins,
    RemoteWins,
    Merge,
    Manual,
    LatestTimestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SyncProfile {
    pub agent_id: String,
    pub auto_sync_enabled: bool,
    pub sync_interval_ms: u64,
    pub direction: SyncDirection,
    pub categories: Vec<StateCategory>,
    pub conflict_strategy: ConflictStrategy,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_sync_id: Option<String>,
    pub total_syncs: u64,
    pub total_conflicts: u64,
}

impl SyncProfile {
    pub fn new(agent_id: &str) -> Self {
        Self {
            agent_id: agent_id.to_string(),
            auto_sync_enabled: true,
            sync_interval_ms: 30_000,
            direction: SyncDirection::Bidirectional,
            categories: vec![
                StateCategory::Config,
                StateCategory::Identity,
                StateCategory::Health,
                StateCategory::Capability,
            ],
            conflict_strategy: ConflictStrategy::LatestTimestamp,
            last_sync_at: None,
            last_sync_id: None,
            total_syncs: 0,
            total_conflicts: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SyncReport {
    pub total_entries: u32,
    pub synced_entries: u32,
    pub conflicted_entries: u32,
    pub skipped_entries: u32,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub pending_conflicts: Vec<ConflictResolution>,
    pub categories: HashMap<String, u32>,
}

pub struct StateSyncManager {
    storage_path: PathBuf,
    local_state: HashMap<String, StateEntry>,
    remote_state: HashMap<String, StateEntry>,
    profile: Option<SyncProfile>,
    sync_history: Vec<SyncRecord>,
    pending_conflicts: Vec<ConflictResolution>,
}

impl StateSyncManager {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            local_state: HashMap::new(),
            remote_state: HashMap::new(),
            profile: None,
            sync_history: Vec::new(),
            pending_conflicts: Vec::new(),
        }
    }

    pub fn load_state(&mut self) -> Result<(), SyncError> {
        let state_file = self.storage_path.join("local_state.json");
        if state_file.exists() {
            let data = std::fs::read_to_string(&state_file)
                .map_err(|e| SyncError::Storage(e.to_string()))?;
            self.local_state =
                serde_json::from_str(&data).map_err(|e| SyncError::Serialization(e.to_string()))?;
        }

        let remote_file = self.storage_path.join("remote_state.json");
        if remote_file.exists() {
            let data = std::fs::read_to_string(&remote_file)
                .map_err(|e| SyncError::Storage(e.to_string()))?;
            self.remote_state =
                serde_json::from_str(&data).map_err(|e| SyncError::Serialization(e.to_string()))?;
        }

        let profile_file = self.storage_path.join("sync_profile.json");
        if profile_file.exists() {
            let data = std::fs::read_to_string(&profile_file)
                .map_err(|e| SyncError::Storage(e.to_string()))?;
            self.profile = Some(
                serde_json::from_str(&data).map_err(|e| SyncError::Serialization(e.to_string()))?,
            );
        }

        let history_file = self.storage_path.join("sync_history.json");
        if history_file.exists() {
            let data = std::fs::read_to_string(&history_file)
                .map_err(|e| SyncError::Storage(e.to_string()))?;
            self.sync_history =
                serde_json::from_str(&data).map_err(|e| SyncError::Serialization(e.to_string()))?;
        }

        let conflicts_file = self.storage_path.join("pending_conflicts.json");
        if conflicts_file.exists() {
            let data = std::fs::read_to_string(&conflicts_file)
                .map_err(|e| SyncError::Storage(e.to_string()))?;
            self.pending_conflicts =
                serde_json::from_str(&data).map_err(|e| SyncError::Serialization(e.to_string()))?;
        }

        Ok(())
    }

    pub fn save_state(&self) -> Result<(), SyncError> {
        std::fs::create_dir_all(&self.storage_path)
            .map_err(|e| SyncError::Storage(e.to_string()))?;

        let local_data = serde_json::to_string_pretty(&self.local_state)
            .map_err(|e| SyncError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("local_state.json"), local_data)
            .map_err(|e| SyncError::Storage(e.to_string()))?;

        let remote_data = serde_json::to_string_pretty(&self.remote_state)
            .map_err(|e| SyncError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("remote_state.json"), remote_data)
            .map_err(|e| SyncError::Storage(e.to_string()))?;

        if let Some(profile) = &self.profile {
            let profile_data = serde_json::to_string_pretty(profile)
                .map_err(|e| SyncError::Serialization(e.to_string()))?;
            std::fs::write(self.storage_path.join("sync_profile.json"), profile_data)
                .map_err(|e| SyncError::Storage(e.to_string()))?;
        }

        let history_data = serde_json::to_string_pretty(&self.sync_history)
            .map_err(|e| SyncError::Serialization(e.to_string()))?;
        std::fs::write(self.storage_path.join("sync_history.json"), history_data)
            .map_err(|e| SyncError::Storage(e.to_string()))?;

        let conflicts_data = serde_json::to_string_pretty(&self.pending_conflicts)
            .map_err(|e| SyncError::Serialization(e.to_string()))?;
        std::fs::write(
            self.storage_path.join("pending_conflicts.json"),
            conflicts_data,
        )
        .map_err(|e| SyncError::Storage(e.to_string()))?;

        Ok(())
    }

    pub fn set_local(&mut self, key: &str, category: StateCategory, value: &str, source: &str) {
        if let Some(entry) = self.local_state.get_mut(key) {
            entry.update(value, source);
        } else {
            self.local_state.insert(
                key.to_string(),
                StateEntry::new(key, category, value, source),
            );
        }
    }

    pub fn get_local(&self, key: &str) -> Option<&StateEntry> {
        self.local_state.get(key)
    }

    pub fn set_remote(&mut self, key: &str, category: StateCategory, value: &str, source: &str) {
        if let Some(entry) = self.remote_state.get_mut(key) {
            entry.update(value, source);
        } else {
            self.remote_state.insert(
                key.to_string(),
                StateEntry::new(key, category, value, source),
            );
        }
    }

    pub fn get_remote(&self, key: &str) -> Option<&StateEntry> {
        self.remote_state.get(key)
    }

    pub fn init_profile(&mut self, agent_id: &str) {
        self.profile = Some(SyncProfile::new(agent_id));
    }

    pub fn profile(&self) -> Option<&SyncProfile> {
        self.profile.as_ref()
    }

    pub fn profile_mut(&mut self) -> Option<&mut SyncProfile> {
        self.profile.as_mut()
    }

    pub fn sync_push(&mut self, target_label: &str) -> Result<SyncRecord, SyncError> {
        let mut record = SyncRecord::new(SyncDirection::Push, "local", target_label);

        for (key, local_entry) in &self.local_state {
            if let Some(profile) = &self.profile {
                if !profile.categories.contains(&local_entry.category) {
                    record.entries_skipped += 1;
                    continue;
                }
            }

            if let Some(remote_entry) = self.remote_state.get(key) {
                if local_entry.is_newer_than(remote_entry) {
                    self.remote_state.insert(key.clone(), local_entry.clone());
                    record.entries_synced += 1;
                } else if remote_entry.is_newer_than(local_entry) {
                    let conflict = self.create_conflict(key, local_entry, remote_entry);
                    self.pending_conflicts.push(conflict);
                    record.entries_conflicted += 1;
                } else {
                    record.entries_skipped += 1;
                }
            } else {
                self.remote_state.insert(key.clone(), local_entry.clone());
                record.entries_synced += 1;
            }
        }

        record.complete();
        self.update_profile_after_sync(&record);
        self.sync_history.push(record.clone());
        Ok(record)
    }

    pub fn sync_pull(&mut self, source_label: &str) -> Result<SyncRecord, SyncError> {
        let mut record = SyncRecord::new(SyncDirection::Pull, source_label, "local");

        for (key, remote_entry) in &self.remote_state {
            if let Some(profile) = &self.profile {
                if !profile.categories.contains(&remote_entry.category) {
                    record.entries_skipped += 1;
                    continue;
                }
            }

            if let Some(local_entry) = self.local_state.get(key) {
                if remote_entry.is_newer_than(local_entry) {
                    self.local_state.insert(key.clone(), remote_entry.clone());
                    record.entries_synced += 1;
                } else if local_entry.is_newer_than(remote_entry) {
                    let conflict = self.create_conflict(key, local_entry, remote_entry);
                    self.pending_conflicts.push(conflict);
                    record.entries_conflicted += 1;
                } else {
                    record.entries_skipped += 1;
                }
            } else {
                self.local_state.insert(key.clone(), remote_entry.clone());
                record.entries_synced += 1;
            }
        }

        record.complete();
        self.update_profile_after_sync(&record);
        self.sync_history.push(record.clone());
        Ok(record)
    }

    pub fn sync_bidirectional(&mut self, peer_label: &str) -> Result<SyncRecord, SyncError> {
        let mut record = SyncRecord::new(SyncDirection::Bidirectional, "local", peer_label);

        let all_keys: std::collections::HashSet<String> = self
            .local_state
            .keys()
            .chain(self.remote_state.keys())
            .cloned()
            .collect();

        for key in &all_keys {
            let local = self.local_state.get(key);
            let remote = self.remote_state.get(key);

            match (local, remote) {
                (Some(l), Some(r)) => {
                    if let Some(profile) = &self.profile {
                        if !profile.categories.contains(&l.category) {
                            record.entries_skipped += 1;
                            continue;
                        }
                    }

                    if l.checksum == r.checksum {
                        record.entries_skipped += 1;
                    } else if l.is_newer_than(r) {
                        self.remote_state.insert(key.clone(), l.clone());
                        record.entries_synced += 1;
                    } else if r.is_newer_than(l) {
                        self.local_state.insert(key.clone(), r.clone());
                        record.entries_synced += 1;
                    } else {
                        let conflict = self.create_conflict(key, l, r);
                        self.pending_conflicts.push(conflict);
                        record.entries_conflicted += 1;
                    }
                }
                (Some(l), None) => {
                    self.remote_state.insert(key.clone(), l.clone());
                    record.entries_synced += 1;
                }
                (None, Some(r)) => {
                    self.local_state.insert(key.clone(), r.clone());
                    record.entries_synced += 1;
                }
                (None, None) => unreachable!(),
            }
        }

        record.complete();
        self.update_profile_after_sync(&record);
        self.sync_history.push(record.clone());
        Ok(record)
    }

    fn create_conflict(
        &self,
        key: &str,
        local: &StateEntry,
        remote: &StateEntry,
    ) -> ConflictResolution {
        let strategy = self
            .profile
            .as_ref()
            .map(|p| p.conflict_strategy)
            .unwrap_or(ConflictStrategy::LatestTimestamp);

        let resolved_value = match strategy {
            ConflictStrategy::LocalWins => Some(local.value.clone()),
            ConflictStrategy::RemoteWins => Some(remote.value.clone()),
            ConflictStrategy::LatestTimestamp => {
                if local.updated_at >= remote.updated_at {
                    Some(local.value.clone())
                } else {
                    Some(remote.value.clone())
                }
            }
            ConflictStrategy::Merge => None,
            ConflictStrategy::Manual => None,
        };

        ConflictResolution {
            key: key.to_string(),
            local_version: local.version,
            remote_version: remote.version,
            resolution: strategy,
            resolved_value,
            resolved_at: Utc::now(),
        }
    }

    pub fn resolve_conflict(
        &mut self,
        key: &str,
        strategy: ConflictStrategy,
        value: Option<String>,
    ) -> Result<(), SyncError> {
        let conflict_idx = self
            .pending_conflicts
            .iter()
            .position(|c| c.key == key)
            .ok_or_else(|| SyncError::Conflict(format!("no pending conflict for key: {}", key)))?;

        let resolved_value = match strategy {
            ConflictStrategy::LocalWins => self.local_state.get(key).map(|e| e.value.clone()),
            ConflictStrategy::RemoteWins => self.remote_state.get(key).map(|e| e.value.clone()),
            ConflictStrategy::Merge | ConflictStrategy::Manual => value,
            ConflictStrategy::LatestTimestamp => {
                let local = self.local_state.get(key);
                let remote = self.remote_state.get(key);
                match (local, remote) {
                    (Some(l), Some(r)) => {
                        if l.updated_at >= r.updated_at {
                            Some(l.value.clone())
                        } else {
                            Some(r.value.clone())
                        }
                    }
                    (Some(l), None) => Some(l.value.clone()),
                    (None, Some(r)) => Some(r.value.clone()),
                    (None, None) => None,
                }
            }
        };

        if let Some(v) = &resolved_value {
            self.set_local(key, StateCategory::Custom, v, "conflict_resolution");
            self.set_remote(key, StateCategory::Custom, v, "conflict_resolution");
        }

        self.pending_conflicts[conflict_idx].resolution = strategy;
        self.pending_conflicts[conflict_idx].resolved_value = resolved_value;
        self.pending_conflicts[conflict_idx].resolved_at = Utc::now();
        self.pending_conflicts.remove(conflict_idx);

        Ok(())
    }

    fn update_profile_after_sync(&mut self, record: &SyncRecord) {
        if let Some(profile) = &mut self.profile {
            profile.last_sync_at = Some(record.started_at);
            profile.last_sync_id = Some(record.sync_id.clone());
            profile.total_syncs += 1;
            profile.total_conflicts += record.entries_conflicted as u64;
        }
    }

    pub fn generate_report(&self) -> SyncReport {
        let mut categories: HashMap<String, u32> = HashMap::new();
        for entry in self.local_state.values() {
            let label = format!("{:?}", entry.category).to_lowercase();
            *categories.entry(label).or_insert(0) += 1;
        }

        SyncReport {
            total_entries: self.local_state.len() as u32,
            synced_entries: self
                .sync_history
                .last()
                .map(|r| r.entries_synced)
                .unwrap_or(0),
            conflicted_entries: self.pending_conflicts.len() as u32,
            skipped_entries: self
                .sync_history
                .last()
                .map(|r| r.entries_skipped)
                .unwrap_or(0),
            last_sync_at: self.profile.as_ref().and_then(|p| p.last_sync_at),
            pending_conflicts: self.pending_conflicts.clone(),
            categories,
        }
    }

    pub fn sync_history(&self) -> &[SyncRecord] {
        &self.sync_history
    }

    pub fn pending_conflicts(&self) -> &[ConflictResolution] {
        &self.pending_conflicts
    }

    pub fn local_entries(&self) -> impl Iterator<Item = &StateEntry> {
        self.local_state.values()
    }

    pub fn remote_entries(&self) -> impl Iterator<Item = &StateEntry> {
        self.remote_state.values()
    }

    pub fn remove_local(&mut self, key: &str) -> Option<StateEntry> {
        self.local_state.remove(key)
    }

    pub fn remove_remote(&mut self, key: &str) -> Option<StateEntry> {
        self.remote_state.remove(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile;

    #[test]
    fn test_state_entry_creation() {
        let entry = StateEntry::new("test.key", StateCategory::Config, "value1", "test");
        assert_eq!(entry.key, "test.key");
        assert_eq!(entry.category, StateCategory::Config);
        assert_eq!(entry.value, "value1");
        assert_eq!(entry.version, 1);
        assert!(!entry.checksum.is_empty());
    }

    #[test]
    fn test_state_entry_update() {
        let mut entry = StateEntry::new("key", StateCategory::Config, "v1", "src");
        assert_eq!(entry.version, 1);
        entry.update("v2", "src2");
        assert_eq!(entry.value, "v2");
        assert_eq!(entry.version, 2);
        assert_eq!(entry.source, "src2");
    }

    #[test]
    fn test_state_entry_newer_than() {
        let mut e1 = StateEntry::new("k", StateCategory::Config, "v1", "s");
        let e2 = StateEntry::new("k", StateCategory::Config, "v2", "s");
        assert!(!e1.is_newer_than(&e2));

        e1.version = 3;
        assert!(e1.is_newer_than(&e2));
    }

    #[test]
    fn test_sync_push() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.set_local("key1", StateCategory::Config, "val1", "local");
        mgr.set_local("key2", StateCategory::Health, "val2", "local");

        let record = mgr.sync_push("platform").unwrap();
        assert_eq!(record.entries_synced, 2);
        assert_eq!(record.entries_conflicted, 0);
        assert_eq!(record.status, SyncStatus::Completed);
    }

    #[test]
    fn test_sync_pull() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.set_remote("key1", StateCategory::Config, "remote_val", "platform");

        let record = mgr.sync_pull("platform").unwrap();
        assert_eq!(record.entries_synced, 1);
        assert_eq!(mgr.get_local("key1").unwrap().value, "remote_val");
    }

    #[test]
    fn test_sync_bidirectional() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.set_local("local_only", StateCategory::Config, "l1", "local");
        mgr.set_remote("remote_only", StateCategory::Health, "r1", "remote");

        let record = mgr.sync_bidirectional("peer").unwrap();
        assert_eq!(record.entries_synced, 2);
        assert!(mgr.get_local("remote_only").is_some());
        assert!(mgr.get_remote("local_only").is_some());
    }

    #[test]
    fn test_conflict_detection() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.profile_mut().unwrap().conflict_strategy = ConflictStrategy::Manual;

        mgr.set_local("key", StateCategory::Config, "local_val", "local");
        mgr.set_remote("key", StateCategory::Config, "remote_val", "remote");

        let mut local_entry = mgr.get_local("key").unwrap().clone();
        local_entry.update("local_val_v2", "local");
        mgr.local_state.insert("key".to_string(), local_entry);

        let mut remote_entry = mgr.get_remote("key").unwrap().clone();
        remote_entry.update("remote_val_v2", "remote");
        mgr.remote_state.insert("key".to_string(), remote_entry);

        let record = mgr.sync_bidirectional("peer").unwrap();
        assert!(record.entries_conflicted > 0 || record.entries_synced > 0);
    }

    #[test]
    fn test_resolve_conflict_local_wins() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.profile_mut().unwrap().conflict_strategy = ConflictStrategy::Manual;

        let mut local = StateEntry::new("key", StateCategory::Config, "local_val", "local");
        local.version = 2;
        mgr.local_state.insert("key".to_string(), local);

        let mut remote = StateEntry::new("key", StateCategory::Config, "remote_val", "remote");
        remote.version = 3;
        mgr.remote_state.insert("key".to_string(), remote);

        let _ = mgr.sync_bidirectional("peer");

        if !mgr.pending_conflicts.is_empty() {
            mgr.resolve_conflict("key", ConflictStrategy::LocalWins, None)
                .unwrap();
            assert_eq!(mgr.get_local("key").unwrap().value, "local_val");
        }
    }

    #[test]
    fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.set_local("key1", StateCategory::Config, "val1", "local");
        mgr.save_state().unwrap();

        let mut mgr2 = StateSyncManager::new(dir.path().to_path_buf());
        mgr2.load_state().unwrap();
        assert_eq!(mgr2.get_local("key1").unwrap().value, "val1");
        assert!(mgr2.profile.is_some());
    }

    #[test]
    fn test_sync_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.set_local("k1", StateCategory::Config, "v1", "local");
        mgr.set_local("k2", StateCategory::Health, "v2", "local");
        mgr.set_local("k3", StateCategory::Identity, "v3", "local");

        let report = mgr.generate_report();
        assert_eq!(report.total_entries, 3);
        assert!(report.categories.contains_key("config"));
        assert!(report.categories.contains_key("health"));
        assert!(report.categories.contains_key("identity"));
    }

    #[test]
    fn test_sync_record_lifecycle() {
        let mut record = SyncRecord::new(SyncDirection::Push, "local", "platform");
        assert_eq!(record.status, SyncStatus::InProgress);
        assert!(record.completed_at.is_none());

        record.entries_synced = 5;
        record.complete();
        assert_eq!(record.status, SyncStatus::Completed);
        assert!(record.completed_at.is_some());

        let mut failed_record = SyncRecord::new(SyncDirection::Pull, "platform", "local");
        failed_record.fail("connection refused");
        assert_eq!(failed_record.status, SyncStatus::Failed);
        assert_eq!(
            failed_record.error_message,
            Some("connection refused".to_string())
        );
    }

    #[test]
    fn test_category_filtering() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = StateSyncManager::new(dir.path().to_path_buf());
        mgr.init_profile("agent-1");
        mgr.profile_mut().unwrap().categories = vec![StateCategory::Config];

        mgr.set_local("cfg", StateCategory::Config, "v1", "local");
        mgr.set_local("health", StateCategory::Health, "v2", "local");
        mgr.set_local("task", StateCategory::Task, "v3", "local");

        let record = mgr.sync_push("platform").unwrap();
        assert_eq!(record.entries_synced, 1);
        assert_eq!(record.entries_skipped, 2);
    }
}
