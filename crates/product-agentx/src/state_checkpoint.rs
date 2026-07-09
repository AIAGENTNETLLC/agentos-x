//! T-STATE-1：状态回滚点（Wave 7 · 状态层补齐）。
//!
//! 让 [`StateStore`] 支持"保存回滚点 + 恢复到回滚点 + diff 对比"。
//!
//! ## 设计
//! - 检查点存储为 JSON 文件（`<storage_dir>/state/checkpoints/<id>.json`）
//! - 全量快照（每次保存完整 entities·简化实现·避免增量合并复杂性）
//! - 最多保留 N 个检查点（默认 50·超出自删最旧）
//! - 与 T-EVID-1 审计联动：回滚操作可被记录
//!
//! ## 安全
//! - 回滚会丢弃当前状态·属高风险操作·调用方需审计
//! - 检查点文件权限 0644（非密钥·但含 agent 工作状态）

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 默认最多保留的检查点数。
const DEFAULT_MAX_CHECKPOINTS: usize = 50;

/// 检查点 ID（`scp_<timestamp>_<counter>`）。
pub type CheckpointId = String;

/// 检查点错误。
#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error("storage dir not available")]
    StorageDirNotAvailable,
    #[error("invalid checkpoint name `{0}` (1-128 chars, no path separators)")]
    InvalidName(String),
    #[error("checkpoint `{0}` not found")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("serialize error: {0}")]
    Serialize(String),
    #[error("deserialize error: {0}")]
    Deserialize(String),
}

/// 检查点元信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointMeta {
    pub id: CheckpointId,
    pub name: String,
    pub created_at: u64,
    pub state_size_bytes: u64,
    pub task_id: Option<String>,
    pub entity_count: usize,
}

/// 状态 diff：当前 vs 检查点。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StateDiff {
    pub checkpoint_id: String,
    pub added: Vec<(String, serde_json::Value)>,
    pub removed: Vec<String>,
    pub modified: Vec<(String, serde_json::Value, serde_json::Value)>,
}

impl StateDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }

    pub fn total_changes(&self) -> usize {
        self.added.len() + self.removed.len() + self.modified.len()
    }
}

/// 回滚结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreResult {
    pub checkpoint_id: String,
    pub restored: bool,
    pub entities_restored: usize,
    pub entities_before: usize,
    pub diff_before_restore: StateDiff,
}

// ─── 校验 ────────────────────────────────────────────────────────────────────

/// 校验检查点名：1-128 字符，禁路径分隔符。
pub fn validate_checkpoint_name(name: &str) -> Result<(), CheckpointError> {
    if name.is_empty() || name.len() > 128 {
        return Err(CheckpointError::InvalidName(name.to_string()));
    }
    let forbidden = ['/', '\\', '\0', '\n', '\r'];
    if name.chars().any(|c| forbidden.contains(&c)) {
        return Err(CheckpointError::InvalidName(name.to_string()));
    }
    Ok(())
}

// ─── 辅助 ────────────────────────────────────────────────────────────────────

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 生成检查点 ID：`scp_<timestamp>_<counter>`。
pub fn generate_checkpoint_id(counter: u64) -> CheckpointId {
    format!("scp_{}_{}", unix_now(), counter)
}

/// 计算扁平 key → value 的 diff。
///
/// `before` = 检查点快照，`after` = 当前状态。
pub fn compute_diff(
    before: &HashMap<String, serde_json::Value>,
    after: &HashMap<String, serde_json::Value>,
    checkpoint_id: &str,
) -> StateDiff {
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();

    for (k, v_after) in after {
        match before.get(k) {
            None => added.push((k.clone(), v_after.clone())),
            Some(v_before) if v_before != v_after => {
                modified.push((k.clone(), v_before.clone(), v_after.clone()))
            }
            _ => {}
        }
    }
    for k in before.keys() {
        if !after.contains_key(k) {
            removed.push(k.clone());
        }
    }

    added.sort_by(|a, b| a.0.cmp(&b.0));
    removed.sort();
    modified.sort_by(|a, b| a.0.cmp(&b.0));

    StateDiff {
        checkpoint_id: checkpoint_id.to_string(),
        added,
        removed,
        modified,
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// StateCheckpointStore
// ══════════════════════════════════════════════════════════════════════════════

/// 状态检查点存储：管理回滚点的保存/恢复/列举/删除/diff。
///
/// 与 [`StateStore`] 配合使用：
/// - `save_checkpoint`：传入当前 entities 的扁平快照 → 存为检查点文件
/// - `restore_checkpoint`：读检查点文件 → 返回 entities → 调用方写回 StateStore
pub struct StateCheckpointStore {
    checkpoints_dir: PathBuf,
    max_checkpoints: usize,
}

impl StateCheckpointStore {
    /// 打开检查点存储：`<storage_dir>/state/checkpoints/`。
    pub fn open(storage_dir: PathBuf) -> Self {
        let checkpoints_dir = storage_dir.join("state").join("checkpoints");
        Self {
            checkpoints_dir,
            max_checkpoints: DEFAULT_MAX_CHECKPOINTS,
        }
    }

    /// 设置最大保留检查点数。
    pub fn with_max_checkpoints(mut self, max: usize) -> Self {
        self.max_checkpoints = max.max(1);
        self
    }

    fn ensure_dir(&self) -> Result<(), CheckpointError> {
        std::fs::create_dir_all(&self.checkpoints_dir)
            .map_err(|e| CheckpointError::Io(e.to_string()))
    }

    fn checkpoint_path(&self, id: &str) -> PathBuf {
        self.checkpoints_dir.join(format!("{id}.json"))
    }

    /// 保存检查点。
    ///
    /// 把 `snapshot`（扁平 key→value）序列化为 JSON 文件。
    /// 返回检查点 ID 和元信息。
    pub fn save_checkpoint(
        &mut self,
        name: &str,
        snapshot: &HashMap<String, serde_json::Value>,
        task_id: Option<&str>,
        counter: u64,
    ) -> Result<(CheckpointId, CheckpointMeta), CheckpointError> {
        tracing::info!(
            name = %name,
            task_id = ?task_id,
            counter = counter,
            entity_count = snapshot.len(),
            "save_checkpoint: enter",
        );
        validate_checkpoint_name(name).map_err(|e| {
            tracing::error!(name = %name, error = %e, "save_checkpoint: invalid name");
            e
        })?;
        self.ensure_dir().map_err(|e| {
            tracing::error!(error = %e, "save_checkpoint: ensure_dir failed");
            e
        })?;

        let id = generate_checkpoint_id(counter);
        let created_at = unix_now();
        let entity_count = snapshot.len();
        let data = CheckpointData {
            id: id.clone(),
            name: name.to_string(),
            created_at,
            task_id: task_id.map(String::from),
            snapshot: snapshot.clone(),
        };
        let serialized = serde_json::to_string_pretty(&data).map_err(|e| {
            let err = CheckpointError::Serialize(e.to_string());
            tracing::error!(error = %err, "save_checkpoint: serialize failed");
            err
        })?;
        let state_size_bytes = serialized.len() as u64;
        std::fs::write(self.checkpoint_path(&id), serialized.as_bytes()).map_err(|e| {
            let err = CheckpointError::Io(e.to_string());
            tracing::error!(checkpoint_id = %id, error = %err, "save_checkpoint: write failed");
            err
        })?;

        let meta = CheckpointMeta {
            id: id.clone(),
            name: name.to_string(),
            created_at,
            state_size_bytes,
            task_id: task_id.map(String::from),
            entity_count,
        };

        self.cleanup_old().map_err(|e| {
            tracing::error!(checkpoint_id = %id, error = %e, "save_checkpoint: cleanup_old failed");
            e
        })?;
        tracing::info!(
            checkpoint_id = %id,
            entity_count = entity_count,
            state_size_bytes = state_size_bytes,
            "save_checkpoint: checkpoint saved",
        );
        Ok((id, meta))
    }

    /// 恢复到检查点：返回快照数据供调用方写回 StateStore。
    ///
    /// **注意**：调用方应在恢复前先 `diff_checkpoint` 记录当前状态与检查点的差异，
    /// 以便审计。
    pub fn restore_checkpoint(
        &self,
        id: &str,
        current_snapshot: &HashMap<String, serde_json::Value>,
    ) -> Result<RestoreResult, CheckpointError> {
        tracing::info!(
            checkpoint_id = %id,
            current_entities = current_snapshot.len(),
            "restore_checkpoint: enter",
        );
        let data = self.read_checkpoint(id).map_err(|e| {
            tracing::error!(checkpoint_id = %id, error = %e, "restore_checkpoint: read_checkpoint failed");
            e
        })?;
        let diff_before_restore = compute_diff(current_snapshot, &data.snapshot, id);
        let entities_before = current_snapshot.len();
        let entities_restored = data.snapshot.len();

        tracing::info!(
            checkpoint_id = %id,
            entities_before = entities_before,
            entities_restored = entities_restored,
            total_changes = diff_before_restore.total_changes(),
            "restore_checkpoint: restored",
        );
        Ok(RestoreResult {
            checkpoint_id: id.to_string(),
            restored: true,
            entities_restored,
            entities_before,
            diff_before_restore,
        })
    }

    /// 获取检查点的快照数据。
    pub fn get_snapshot(&self, id: &str) -> Result<HashMap<String, serde_json::Value>, CheckpointError> {
        tracing::debug!(checkpoint_id = %id, "get_snapshot: enter");
        match self.read_checkpoint(id) {
            Ok(data) => Ok(data.snapshot),
            Err(e) => {
                tracing::warn!(checkpoint_id = %id, error = %e, "get_snapshot: read_checkpoint failed");
                Err(e)
            }
        }
    }

    /// 列出所有检查点（按时间降序·最新在前）。
    pub fn list_checkpoints(&self) -> Result<Vec<CheckpointMeta>, CheckpointError> {
        tracing::debug!("list_checkpoints: enter");
        if !self.checkpoints_dir.exists() {
            return Ok(Vec::new());
        }
        let mut metas = Vec::new();
        let entries = match std::fs::read_dir(&self.checkpoints_dir) {
            Ok(e) => e,
            Err(e) => {
                let err = CheckpointError::Io(e.to_string());
                tracing::warn!(error = %err, "list_checkpoints: read_dir failed");
                return Err(err);
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Ok(data) = serde_json::from_str::<CheckpointData>(&content) {
                    let state_size_bytes = content.len() as u64;
                    metas.push(CheckpointMeta {
                        id: data.id,
                        name: data.name,
                        created_at: data.created_at,
                        state_size_bytes,
                        task_id: data.task_id,
                        entity_count: data.snapshot.len(),
                    });
                }
            }
        }
        metas.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        tracing::debug!(count = metas.len(), "list_checkpoints: ok");
        Ok(metas)
    }

    /// 删除检查点。
    pub fn delete_checkpoint(&mut self, id: &str) -> Result<bool, CheckpointError> {
        tracing::info!(checkpoint_id = %id, "delete_checkpoint: enter");
        let path = self.checkpoint_path(id);
        if !path.exists() {
            tracing::info!(checkpoint_id = %id, "delete_checkpoint: not found, no-op");
            return Ok(false);
        }
        std::fs::remove_file(&path).map_err(|e| {
            let err = CheckpointError::Io(e.to_string());
            tracing::error!(checkpoint_id = %id, error = %err, "delete_checkpoint: remove_file failed");
            err
        })?;
        tracing::info!(checkpoint_id = %id, "delete_checkpoint: deleted");
        Ok(true)
    }

    /// 计算当前状态与检查点的 diff。
    pub fn diff_checkpoint(
        &self,
        id: &str,
        current_snapshot: &HashMap<String, serde_json::Value>,
    ) -> Result<StateDiff, CheckpointError> {
        tracing::debug!(
            checkpoint_id = %id,
            current_entities = current_snapshot.len(),
            "diff_checkpoint: enter",
        );
        let data = self.read_checkpoint(id).map_err(|e| {
            tracing::warn!(checkpoint_id = %id, error = %e, "diff_checkpoint: read_checkpoint failed");
            e
        })?;
        let diff = compute_diff(&data.snapshot, current_snapshot, id);
        tracing::debug!(
            checkpoint_id = %id,
            total_changes = diff.total_changes(),
            "diff_checkpoint: ok",
        );
        Ok(diff)
    }

    /// 清理旧检查点：超过 max_checkpoints 时删除最旧的。
    fn cleanup_old(&mut self) -> Result<(), CheckpointError> {
        let metas = self.list_checkpoints()?;
        if metas.len() <= self.max_checkpoints {
            return Ok(());
        }
        // metas 已按时间降序·保留前 max_checkpoints 个·删除其余
        for meta in metas.iter().skip(self.max_checkpoints) {
            let path = self.checkpoint_path(&meta.id);
            let _ = std::fs::remove_file(&path);
        }
        Ok(())
    }

    fn read_checkpoint(&self, id: &str) -> Result<CheckpointData, CheckpointError> {
        let path = self.checkpoint_path(id);
        if !path.exists() {
            return Err(CheckpointError::NotFound(id.to_string()));
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| CheckpointError::Io(e.to_string()))?;
        serde_json::from_str(&content).map_err(|e| CheckpointError::Deserialize(e.to_string()))
    }

    /// 检查点数量。
    pub fn count(&self) -> usize {
        self.list_checkpoints().map(|m| m.len()).unwrap_or(0)
    }
}

/// 检查点完整数据（落盘格式）。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointData {
    id: String,
    name: String,
    created_at: u64,
    task_id: Option<String>,
    snapshot: HashMap<String, serde_json::Value>,
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn make_snapshot(pairs: &[(&str, serde_json::Value)]) -> HashMap<String, serde_json::Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn store() -> (StateCheckpointStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (StateCheckpointStore::open(dir.path().to_path_buf()), dir)
    }

    // ─── 校验函数 ─────────────────────────────────────────────────────────────

    #[test]
    fn validate_name_accepts_valid() {
        assert!(validate_checkpoint_name("before deploy").is_ok());
        assert!(validate_checkpoint_name("v1.0").is_ok());
        assert!(validate_checkpoint_name("回滚点-001").is_ok());
    }

    #[test]
    fn validate_name_rejects_empty() {
        assert!(validate_checkpoint_name("").is_err());
    }

    #[test]
    fn validate_name_rejects_path_separators() {
        assert!(validate_checkpoint_name("../evil").is_err());
        assert!(validate_checkpoint_name("a\\b").is_err());
        assert!(validate_checkpoint_name("a\0b").is_err());
    }

    #[test]
    fn validate_name_rejects_too_long() {
        let long = "x".repeat(129);
        assert!(validate_checkpoint_name(&long).is_err());
        let ok = "x".repeat(128);
        assert!(validate_checkpoint_name(&ok).is_ok());
    }

    #[test]
    fn checkpoint_id_has_prefix() {
        let id = generate_checkpoint_id(1);
        assert!(id.starts_with("scp_"));
        assert!(id.contains("_1"));
    }

    // ─── compute_diff ─────────────────────────────────────────────────────────

    #[test]
    fn diff_no_changes() {
        let snap = make_snapshot(&[("a.b", json!(1)), ("c.d", json!("x"))]);
        let diff = compute_diff(&snap, &snap, "cp_test");
        assert!(diff.is_empty());
        assert_eq!(diff.total_changes(), 0);
    }

    #[test]
    fn diff_detects_added() {
        let before = make_snapshot(&[("a", json!(1))]);
        let after = make_snapshot(&[("a", json!(1)), ("b", json!(2))]);
        let diff = compute_diff(&before, &after, "cp_test");
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].0, "b");
        assert_eq!(diff.removed.len(), 0);
        assert_eq!(diff.modified.len(), 0);
    }

    #[test]
    fn diff_detects_removed() {
        let before = make_snapshot(&[("a", json!(1)), ("b", json!(2))]);
        let after = make_snapshot(&[("a", json!(1))]);
        let diff = compute_diff(&before, &after, "cp_test");
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0], "b");
        assert_eq!(diff.added.len(), 0);
        assert_eq!(diff.modified.len(), 0);
    }

    #[test]
    fn diff_detects_modified() {
        let before = make_snapshot(&[("a", json!(1))]);
        let after = make_snapshot(&[("a", json!(99))]);
        let diff = compute_diff(&before, &after, "cp_test");
        assert_eq!(diff.modified.len(), 1);
        assert_eq!(diff.modified[0].0, "a");
        assert_eq!(diff.modified[0].1, json!(1));
        assert_eq!(diff.modified[0].2, json!(99));
    }

    #[test]
    fn diff_mixed_changes() {
        let before = make_snapshot(&[("a", json!(1)), ("b", json!(2)), ("c", json!(3))]);
        let after = make_snapshot(&[("a", json!(1)), ("b", json!(99)), ("d", json!(4))]);
        let diff = compute_diff(&before, &after, "cp_test");
        assert_eq!(diff.added.len(), 1);   // d
        assert_eq!(diff.removed.len(), 1); // c
        assert_eq!(diff.modified.len(), 1); // b
        assert_eq!(diff.total_changes(), 3);
        assert!(!diff.is_empty());
    }

    #[test]
    fn diff_sorts_keys() {
        let before = make_snapshot(&[]);
        let after = make_snapshot(&[("z", json!(1)), ("a", json!(2)), ("m", json!(3))]);
        let diff = compute_diff(&before, &after, "cp_test");
        let keys: Vec<&str> = diff.added.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["a", "m", "z"]);
    }

    // ─── StateCheckpointStore ─────────────────────────────────────────────────

    #[test]
    fn save_and_list_checkpoint() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("goal.status", json!("active")), ("goal.count", json!(5))]);
        let (id, meta) = store.save_checkpoint("v1", &snap, Some("task-001"), 1).unwrap();

        assert!(id.starts_with("scp_"));
        assert_eq!(meta.name, "v1");
        assert_eq!(meta.entity_count, 2);
        assert_eq!(meta.task_id, Some("task-001".to_string()));
        assert!(meta.state_size_bytes > 0);

        let list = store.list_checkpoints().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
    }

    #[test]
    fn save_multiple_checkpoints_list_descending() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("a", json!(1))]);

        let (id1, _) = store.save_checkpoint("first", &snap, None, 1).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let (id2, _) = store.save_checkpoint("second", &snap, None, 2).unwrap();

        let list = store.list_checkpoints().unwrap();
        assert_eq!(list.len(), 2);
        // 最新的在前
        assert_eq!(list[0].id, id2);
        assert_eq!(list[1].id, id1);
    }

    #[test]
    fn restore_checkpoint_returns_diff() {
        let (mut store, _d) = store();
        let before_snap = make_snapshot(&[("a", json!(1)), ("b", json!("hello"))]);
        let (id, _) = store.save_checkpoint("v1", &before_snap, None, 1).unwrap();

        // 模拟状态变更
        let current = make_snapshot(&[("a", json!(99)), ("c", json!("new"))]);

        let result = store.restore_checkpoint(&id, &current).unwrap();
        assert!(result.restored);
        assert_eq!(result.entities_before, 2);  // a, c
        assert_eq!(result.entities_restored, 2); // a, b
        assert_eq!(result.diff_before_restore.added.len(), 1);  // b 在 checkpoint 但不在 current
        assert_eq!(result.diff_before_restore.removed.len(), 1); // c 在 current 但不在 checkpoint
        assert_eq!(result.diff_before_restore.modified.len(), 1); // a 改了
    }

    #[test]
    fn get_snapshot_returns_saved_data() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("x", json!(42)), ("y", json!("test"))]);
        let (id, _) = store.save_checkpoint("v1", &snap, None, 1).unwrap();

        let recovered = store.get_snapshot(&id).unwrap();
        assert_eq!(recovered.get("x"), Some(&json!(42)));
        assert_eq!(recovered.get("y"), Some(&json!("test")));
    }

    #[test]
    fn restore_nonexistent_fails() {
        let (store, _d) = store();
        let current = make_snapshot(&[]);
        let result = store.restore_checkpoint("scp_nonexistent", &current);
        assert!(result.is_err());
        match result.unwrap_err() {
            CheckpointError::NotFound(id) => assert_eq!(id, "scp_nonexistent"),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn delete_checkpoint_removes_file() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("a", json!(1))]);
        let (id, _) = store.save_checkpoint("v1", &snap, None, 1).unwrap();

        assert!(store.delete_checkpoint(&id).unwrap());
        assert!(!store.delete_checkpoint(&id).unwrap()); // 已删·返回 false
        assert!(store.list_checkpoints().unwrap().is_empty());
    }

    #[test]
    fn diff_checkpoint_compares_current_with_saved() {
        let (mut store, _d) = store();
        let saved = make_snapshot(&[("a", json!(1)), ("b", json!(2))]);
        let (id, _) = store.save_checkpoint("v1", &saved, None, 1).unwrap();

        let current = make_snapshot(&[("a", json!(1)), ("b", json!(99)), ("c", json!(3))]);
        let diff = store.diff_checkpoint(&id, &current).unwrap();

        assert_eq!(diff.added.len(), 1);   // c
        assert_eq!(diff.removed.len(), 0);
        assert_eq!(diff.modified.len(), 1); // b
    }

    #[test]
    fn cleanup_old_removes_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = StateCheckpointStore::open(dir.path().to_path_buf())
            .with_max_checkpoints(3);
        let snap = make_snapshot(&[("a", json!(1))]);

        for i in 0..5 {
            store.save_checkpoint(&format!("v{i}"), &snap, None, i as u64).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }

        let list = store.list_checkpoints().unwrap();
        assert_eq!(list.len(), 3); // 只保留 3 个
        // 最旧的 2 个被删·保留最新 3 个
        assert!(list.iter().all(|m| !m.name.starts_with("v0") && !m.name.starts_with("v1")));
    }

    #[test]
    fn list_empty_when_no_checkpoints() {
        let (store, _d) = store();
        let list = store.list_checkpoints().unwrap();
        assert!(list.is_empty());
        assert_eq!(store.count(), 0);
    }

    #[test]
    fn save_rejects_invalid_name() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[]);
        let result = store.save_checkpoint("../evil", &snap, None, 1);
        assert!(result.is_err());
    }

    #[test]
    fn persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let snap = make_snapshot(&[("a", json!(1))]);

        let id = {
            let mut store = StateCheckpointStore::open(dir.path().to_path_buf());
            let (id, _) = store.save_checkpoint("v1", &snap, None, 1).unwrap();
            id
        };

        let store2 = StateCheckpointStore::open(dir.path().to_path_buf());
        let list = store2.list_checkpoints().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        let recovered = store2.get_snapshot(&id).unwrap();
        assert_eq!(recovered.get("a"), Some(&json!(1)));
    }

    #[test]
    fn checkpoint_with_task_id_stored() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("a", json!(1))]);
        let (id, meta) = store.save_checkpoint("deploy", &snap, Some("task-abc"), 1).unwrap();

        let list = store.list_checkpoints().unwrap();
        assert_eq!(list[0].task_id, Some("task-abc".to_string()));
        assert_eq!(meta.task_id, Some("task-abc".to_string()));
    }

    #[test]
    fn large_snapshot_saved_correctly() {
        let (mut store, _d) = store();
        let mut snap = HashMap::new();
        for i in 0..100 {
            snap.insert(format!("entity_{i}.field"), json!(i));
        }
        let (id, meta) = store.save_checkpoint("big", &snap, None, 1).unwrap();
        assert_eq!(meta.entity_count, 100);

        let recovered = store.get_snapshot(&id).unwrap();
        assert_eq!(recovered.len(), 100);
        assert_eq!(recovered.get("entity_50.field"), Some(&json!(50)));
    }

    #[test]
    fn restore_result_diff_uses_correct_checkpoint_id() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("a", json!(1))]);
        let (id, _) = store.save_checkpoint("v1", &snap, None, 1).unwrap();

        let current = make_snapshot(&[("a", json!(2))]);
        let result = store.restore_checkpoint(&id, &current).unwrap();
        assert_eq!(result.diff_before_restore.checkpoint_id, id);
    }

    #[test]
    fn with_max_checkpoints_sets_minimum_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateCheckpointStore::open(dir.path().to_path_buf()).with_max_checkpoints(0);
        assert_eq!(store.max_checkpoints, 1);
    }

    #[test]
    fn diff_checkpoint_not_found_fails() {
        let (store, _d) = store();
        let current = make_snapshot(&[]);
        let result = store.diff_checkpoint("scp_missing", &current);
        assert!(result.is_err());
    }

    #[test]
    fn save_checkpoint_with_unicode_name() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("a", json!(1))]);
        let (id, meta) = store.save_checkpoint("部署前回滚点", &snap, None, 1).unwrap();
        assert_eq!(meta.name, "部署前回滚点");
        let list = store.list_checkpoints().unwrap();
        assert_eq!(list[0].name, "部署前回滚点");
    }

    #[test]
    fn restore_to_empty_state() {
        let (mut store, _d) = store();
        let snap = make_snapshot(&[("a", json!(1)), ("b", json!(2))]);
        let (id, _) = store.save_checkpoint("v1", &snap, None, 1).unwrap();

        let empty = make_snapshot(&[]);
        let result = store.restore_checkpoint(&id, &empty).unwrap();
        assert_eq!(result.entities_before, 0);
        assert_eq!(result.entities_restored, 2);
        // 所有 checkpoint 里的 key 都算 added（在 before 不在 after）
        assert_eq!(result.diff_before_restore.added.len(), 2);
    }

    #[test]
    fn restore_from_empty_checkpoint() {
        let (mut store, _d) = store();
        let empty = make_snapshot(&[]);
        let (id, _) = store.save_checkpoint("empty", &empty, None, 1).unwrap();

        let current = make_snapshot(&[("a", json!(1))]);
        let result = store.restore_checkpoint(&id, &current).unwrap();
        assert_eq!(result.entities_restored, 0);
        assert_eq!(result.diff_before_restore.removed.len(), 1); // a 在 current 不在 checkpoint
    }

    #[test]
    fn overwrite_by_saving_same_name_different_id() {
        let (mut store, _d) = store();
        let snap1 = make_snapshot(&[("a", json!(1))]);
        let snap2 = make_snapshot(&[("a", json!(2))]);

        let (id1, _) = store.save_checkpoint("v1", &snap1, None, 1).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let (id2, _) = store.save_checkpoint("v1", &snap2, None, 2).unwrap();

        // 两个都保留（不同 ID）
        let list = store.list_checkpoints().unwrap();
        assert_eq!(list.len(), 2);
        assert_ne!(id1, id2);
    }
}
