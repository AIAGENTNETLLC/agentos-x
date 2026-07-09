//! T-EVID-1：审计链 + 回滚联动（Wave 7 · 状态层补齐）。
//!
//! 让 [`EvidenceStore`] 的审计条目串成链（prev_hash → current_hash），
//! 支持链完整性校验和篡改检测。
//!
//! ## 设计
//! - 每条审计条目包含 `prev_hash`（前一条的 current_hash）和 `current_hash`（自身哈希）
//! - `current_hash = SHA256(prev_hash || canonical_json(entry_fields))`
//! - 第一条 entry 的 `prev_hash = null`
//! - 篡改任何中间 entry → 后续所有 hash 不匹配 → `chain_verify` 失败
//! - 与 T-STATE-1 联动：`record_rollback` 记录回滚操作到审计链
//!
//! ## 安全
//! - 哈希算法：SHA-256（足够安全·性能可接受）
//! - canonical JSON：key 排序 + 无空格（确保序列化确定性）
//! - 链存储：JSON 文件（`<storage_dir>/audit/chain.jsonl`·每行一条 entry）

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// 审计链条目（扩展 EvidenceStore 的 AuditTrailEntry）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditChainEntry {
    pub sequence: u64,
    pub timestamp: u64,
    pub operator: String,
    pub operation: AuditOp,
    pub target: String,
    pub detail: serde_json::Value,
    pub prev_hash: Option<String>,
    pub current_hash: String,
}

/// 审计操作类型。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuditOp {
    Execute,
    Modify,
    Rollback,
    CheckpointSave,
    CheckpointRestore,
    CheckpointDelete,
    Approve,
    Reject,
    Cancel,
    Other(String),
}

impl AuditOp {
    pub fn as_str(&self) -> &str {
        match self {
            AuditOp::Execute => "execute",
            AuditOp::Modify => "modify",
            AuditOp::Rollback => "rollback",
            AuditOp::CheckpointSave => "checkpoint_save",
            AuditOp::CheckpointRestore => "checkpoint_restore",
            AuditOp::CheckpointDelete => "checkpoint_delete",
            AuditOp::Approve => "approve",
            AuditOp::Reject => "reject",
            AuditOp::Cancel => "cancel",
            AuditOp::Other(s) => s.as_str(),
        }
    }
}

/// 链校验结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainVerifyResult {
    pub valid: bool,
    pub total_entries: u64,
    pub verified_entries: u64,
    pub first_broken_at: Option<u64>,
    pub error: Option<String>,
}

/// 审计链错误。
#[derive(Debug, thiserror::Error)]
pub enum AuditChainError {
    #[error("storage dir not available")]
    StorageDirNotAvailable,
    #[error("io error: {0}")]
    Io(String),
    #[error("serialize error: {0}")]
    Serialize(String),
    #[error("deserialize error: {0}")]
    Deserialize(String),
    #[error("hash mismatch at sequence {0}: expected {1}, got {2}")]
    HashMismatch(u64, String, String),
    #[error("chain broken: prev_hash link missing at sequence {0}")]
    BrokenLink(u64),
}

// ─── 哈希计算 ──────────────────────────────────────────────────────────────────

/// 计算 entry 的 current_hash。
///
/// `current_hash = SHA256(canonical_json(sequence || timestamp || operator || operation || target || detail || prev_hash))`
pub fn compute_entry_hash(entry: &AuditChainEntry) -> String {
    let mut hasher = Sha256::new();
    // canonical 序列化：固定顺序·无空格
    let prev = entry.prev_hash.as_deref().unwrap_or("");
    hasher.update(entry.sequence.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(entry.timestamp.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(entry.operator.as_bytes());
    hasher.update(b"|");
    hasher.update(entry.operation.as_str().as_bytes());
    hasher.update(b"|");
    hasher.update(entry.target.as_bytes());
    hasher.update(b"|");
    // detail 用 canonical JSON
    let detail_str = serde_json::to_string(&entry.detail).unwrap_or_default();
    hasher.update(detail_str.as_bytes());
    hasher.update(b"|");
    hasher.update(prev.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 生成新条目的 hash（给定 prev_hash + entry 字段）。
pub fn compute_hash_for_new(
    sequence: u64,
    timestamp: u64,
    operator: &str,
    operation: &AuditOp,
    target: &str,
    detail: &serde_json::Value,
    prev_hash: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    let prev = prev_hash.unwrap_or("");
    hasher.update(sequence.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(timestamp.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(operator.as_bytes());
    hasher.update(b"|");
    hasher.update(operation.as_str().as_bytes());
    hasher.update(b"|");
    hasher.update(target.as_bytes());
    hasher.update(b"|");
    let detail_str = serde_json::to_string(detail).unwrap_or_default();
    hasher.update(detail_str.as_bytes());
    hasher.update(b"|");
    hasher.update(prev.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ══════════════════════════════════════════════════════════════════════════════
// AuditChain
// ══════════════════════════════════════════════════════════════════════════════

/// 审计链存储：append-only JSONL 文件。
///
/// 每行一条 `AuditChainEntry`·格式：`<canonical_json>\n`
pub struct AuditChain {
    chain_file: PathBuf,
}

impl AuditChain {
    /// 打开审计链：`<storage_dir>/audit/chain.jsonl`
    pub fn open(storage_dir: PathBuf) -> Self {
        let chain_file = storage_dir.join("audit").join("chain.jsonl");
        Self { chain_file }
    }

    fn ensure_dir(&self) -> Result<(), AuditChainError> {
        if let Some(parent) = self.chain_file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AuditChainError::Io(e.to_string()))?;
        }
        Ok(())
    }

    /// 读取整条链。
    pub fn read_all(&self) -> Result<Vec<AuditChainEntry>, AuditChainError> {
        if !self.chain_file.exists() {
            return Ok(Vec::new());
        }
        let file = std::fs::File::open(&self.chain_file)
            .map_err(|e| AuditChainError::Io(e.to_string()))?;
        let reader = BufReader::new(file);
        let mut entries = Vec::new();
        for (line_num, line) in reader.lines().enumerate() {
            let line = line.map_err(|e| AuditChainError::Io(e.to_string()))?;
            if line.trim().is_empty() {
                continue;
            }
            let entry: AuditChainEntry = serde_json::from_str(&line).map_err(|e| {
                AuditChainError::Deserialize(format!("line {}: {}", line_num + 1, e))
            })?;
            entries.push(entry);
        }
        Ok(entries)
    }

    /// 当前链头 hash（最后一条 entry 的 current_hash）。
    pub fn audit_chain_head(&self) -> Result<Option<String>, AuditChainError> {
        tracing::debug!("audit_chain_head: enter");
        let entries = self.read_all().map_err(|e| {
            tracing::warn!(error = %e, "audit_chain_head: read_all failed");
            e
        })?;
        Ok(entries.last().map(|e| e.current_hash.clone()))
    }

    /// 当前链长度。
    pub fn len(&self) -> Result<u64, AuditChainError> {
        Ok(self.read_all()?.len() as u64)
    }

    /// 追加一条审计条目。
    ///
    /// 自动计算 prev_hash（从链头取）和 current_hash。
    pub fn append(
        &self,
        operator: &str,
        operation: AuditOp,
        target: &str,
        detail: serde_json::Value,
    ) -> Result<AuditChainEntry, AuditChainError> {
        tracing::info!(
            operator = %operator,
            operation = %operation.as_str(),
            target = %target,
            "append: enter",
        );
        self.ensure_dir().map_err(|e| {
            tracing::error!(error = %e, "append: ensure_dir failed");
            e
        })?;
        let entries = self.read_all().map_err(|e| {
            tracing::error!(error = %e, "append: read_all failed");
            e
        })?;
        let sequence = entries.len() as u64;
        let prev_hash = entries.last().map(|e| e.current_hash.clone());
        let timestamp = unix_now();

        let current_hash = compute_hash_for_new(
            sequence,
            timestamp,
            operator,
            &operation,
            target,
            &detail,
            prev_hash.as_deref(),
        );

        let entry = AuditChainEntry {
            sequence,
            timestamp,
            operator: operator.to_string(),
            operation,
            target: target.to_string(),
            detail,
            prev_hash,
            current_hash,
        };

        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.chain_file)
            .map_err(|e| {
                let err = AuditChainError::Io(e.to_string());
                tracing::error!(error = %err, "append: open file failed");
                err
            })?;
        let line = serde_json::to_string(&entry).map_err(|e| {
            let err = AuditChainError::Serialize(e.to_string());
            tracing::error!(error = %err, "append: serialize failed");
            err
        })?;
        writeln!(file, "{line}").map_err(|e| {
            let err = AuditChainError::Io(e.to_string());
            tracing::error!(error = %err, "append: write failed");
            err
        })?;

        tracing::info!(
            sequence = entry.sequence,
            operator = %entry.operator,
            operation = %entry.operation.as_str(),
            target = %entry.target,
            "append: entry appended",
        );
        Ok(entry)
    }

    /// 记录回滚操作（与 T-STATE-1 联动）。
    pub fn record_rollback(
        &self,
        checkpoint_id: &str,
        reason: &str,
        operator: &str,
    ) -> Result<AuditChainEntry, AuditChainError> {
        tracing::info!(
            checkpoint_id = %checkpoint_id,
            reason = %reason,
            operator = %operator,
            "record_rollback: enter",
        );
        let detail = serde_json::json!({
            "checkpoint_id": checkpoint_id,
            "reason": reason,
        });
        self.append(operator, AuditOp::Rollback, checkpoint_id, detail).map_err(|e| {
            tracing::error!(
                checkpoint_id = %checkpoint_id,
                operator = %operator,
                error = %e,
                "record_rollback: append failed",
            );
            e
        })
    }

    /// 记录检查点保存。
    pub fn record_checkpoint_save(
        &self,
        checkpoint_id: &str,
        name: &str,
        operator: &str,
    ) -> Result<AuditChainEntry, AuditChainError> {
        tracing::info!(
            checkpoint_id = %checkpoint_id,
            name = %name,
            operator = %operator,
            "record_checkpoint_save: enter",
        );
        let detail = serde_json::json!({
            "checkpoint_id": checkpoint_id,
            "name": name,
        });
        self.append(operator, AuditOp::CheckpointSave, checkpoint_id, detail).map_err(|e| {
            tracing::error!(
                checkpoint_id = %checkpoint_id,
                operator = %operator,
                error = %e,
                "record_checkpoint_save: append failed",
            );
            e
        })
    }

    /// 记录检查点恢复。
    pub fn record_checkpoint_restore(
        &self,
        checkpoint_id: &str,
        entities_restored: usize,
        operator: &str,
    ) -> Result<AuditChainEntry, AuditChainError> {
        tracing::info!(
            checkpoint_id = %checkpoint_id,
            entities_restored = entities_restored,
            operator = %operator,
            "record_checkpoint_restore: enter",
        );
        let detail = serde_json::json!({
            "checkpoint_id": checkpoint_id,
            "entities_restored": entities_restored,
        });
        self.append(operator, AuditOp::CheckpointRestore, checkpoint_id, detail).map_err(|e| {
            tracing::error!(
                checkpoint_id = %checkpoint_id,
                operator = %operator,
                error = %e,
                "record_checkpoint_restore: append failed",
            );
            e
        })
    }

    /// 校验整条链完整性。
    ///
    /// 检查每条 entry 的：
    /// 1. `current_hash` 与重算结果一致
    /// 2. `prev_hash` 与前一条的 `current_hash` 一致
    pub fn audit_chain_verify(&self) -> Result<ChainVerifyResult, AuditChainError> {
        tracing::info!("audit_chain_verify: enter");
        let entries = self.read_all().map_err(|e| {
            tracing::error!(error = %e, "audit_chain_verify: read_all failed");
            e
        })?;
        let total = entries.len() as u64;
        let mut verified: u64 = 0;
        let mut prev_hash: Option<String> = None;

        for entry in &entries {
            // 检查 prev_hash 链接
            if entry.prev_hash != prev_hash {
                let result = ChainVerifyResult {
                    valid: false,
                    total_entries: total,
                    verified_entries: verified,
                    first_broken_at: Some(entry.sequence),
                    error: Some(format!(
                        "broken link at sequence {}: prev_hash mismatch",
                        entry.sequence
                    )),
                };
                tracing::info!(
                    valid = result.valid,
                    total = result.total_entries,
                    verified = result.verified_entries,
                    broken_at = entry.sequence,
                    "audit_chain_verify: done (broken link)",
                );
                return Ok(result);
            }
            // 重算 current_hash
            let recomputed = compute_entry_hash(entry);
            if recomputed != entry.current_hash {
                let result = ChainVerifyResult {
                    valid: false,
                    total_entries: total,
                    verified_entries: verified,
                    first_broken_at: Some(entry.sequence),
                    error: Some(format!(
                        "hash mismatch at sequence {}: expected {}, got {}",
                        entry.sequence, recomputed, entry.current_hash
                    )),
                };
                tracing::info!(
                    valid = result.valid,
                    total = result.total_entries,
                    verified = result.verified_entries,
                    broken_at = entry.sequence,
                    "audit_chain_verify: done (hash mismatch)",
                );
                return Ok(result);
            }
            verified += 1;
            prev_hash = Some(entry.current_hash.clone());
        }

        let result = ChainVerifyResult {
            valid: true,
            total_entries: total,
            verified_entries: verified,
            first_broken_at: None,
            error: None,
        };
        tracing::info!(
            valid = result.valid,
            total = result.total_entries,
            verified = result.verified_entries,
            "audit_chain_verify: done",
        );
        Ok(result)
    }

    /// 按序列号范围查询条目。
    pub fn query_range(
        &self,
        from_seq: u64,
        to_seq: u64,
    ) -> Result<Vec<AuditChainEntry>, AuditChainError> {
        tracing::debug!(
            from_seq = from_seq,
            to_seq = to_seq,
            "query_range: enter",
        );
        let entries = self.read_all().map_err(|e| {
            tracing::warn!(
                from_seq = from_seq,
                to_seq = to_seq,
                error = %e,
                "query_range: read_all failed",
            );
            e
        })?;
        Ok(entries
            .into_iter()
            .filter(|e| e.sequence >= from_seq && e.sequence <= to_seq)
            .collect())
    }

    /// 按操作类型查询。
    pub fn query_by_op(&self, op: &AuditOp) -> Result<Vec<AuditChainEntry>, AuditChainError> {
        tracing::debug!(op = %op.as_str(), "query_by_op: enter");
        let entries = self.read_all().map_err(|e| {
            tracing::warn!(op = %op.as_str(), error = %e, "query_by_op: read_all failed");
            e
        })?;
        Ok(entries
            .into_iter()
            .filter(|e| e.operation.as_str() == op.as_str())
            .collect())
    }

    /// 按目标查询。
    pub fn query_by_target(
        &self,
        target: &str,
    ) -> Result<Vec<AuditChainEntry>, AuditChainError> {
        tracing::debug!(target = %target, "query_by_target: enter");
        let entries = self.read_all().map_err(|e| {
            tracing::warn!(target = %target, error = %e, "query_by_target: read_all failed");
            e
        })?;
        Ok(entries
            .into_iter()
            .filter(|e| e.target == target)
            .collect())
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chain() -> (AuditChain, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (AuditChain::open(dir.path().to_path_buf()), dir)
    }

    // ─── 哈希计算 ─────────────────────────────────────────────────────────────

    #[test]
    fn compute_hash_deterministic() {
        let h1 = compute_hash_for_new(
            0, 1000, "agent", &AuditOp::Execute, "target", &json!({"k":"v"}), None,
        );
        let h2 = compute_hash_for_new(
            0, 1000, "agent", &AuditOp::Execute, "target", &json!({"k":"v"}), None,
        );
        assert_eq!(h1, h2);
    }

    #[test]
    fn compute_hash_changes_on_different_input() {
        let h1 = compute_hash_for_new(
            0, 1000, "agent", &AuditOp::Execute, "target", &json!({}), None,
        );
        let h2 = compute_hash_for_new(
            0, 1000, "agent", &AuditOp::Execute, "target2", &json!({}), None,
        );
        assert_ne!(h1, h2);
    }

    #[test]
    fn compute_hash_changes_with_prev_hash() {
        let h1 = compute_hash_for_new(
            0, 1000, "agent", &AuditOp::Execute, "t", &json!({}), None,
        );
        let h2 = compute_hash_for_new(
            0, 1000, "agent", &AuditOp::Execute, "t", &json!({}), Some("abc123"),
        );
        assert_ne!(h1, h2);
    }

    #[test]
    fn hash_is_hex_string() {
        let h = compute_hash_for_new(
            0, 0, "x", &AuditOp::Execute, "t", &json!({}), None,
        );
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(h.len(), 64); // SHA-256 = 32 bytes = 64 hex chars
    }

    #[test]
    fn audit_op_as_str_works() {
        assert_eq!(AuditOp::Execute.as_str(), "execute");
        assert_eq!(AuditOp::Rollback.as_str(), "rollback");
        assert_eq!(AuditOp::CheckpointSave.as_str(), "checkpoint_save");
        assert_eq!(AuditOp::Other("custom".to_string()).as_str(), "custom");
    }

    // ─── AuditChain append ────────────────────────────────────────────────────

    #[test]
    fn append_first_entry_has_null_prev_hash() {
        let (chain, _d) = chain();
        let entry = chain.append("agent-1", AuditOp::Execute, "task-1", json!({})).unwrap();
        assert_eq!(entry.sequence, 0);
        assert!(entry.prev_hash.is_none());
        assert!(!entry.current_hash.is_empty());
    }

    #[test]
    fn append_multiple_entries_chain_links() {
        let (chain, _d) = chain();
        let e1 = chain.append("agent", AuditOp::Execute, "t1", json!({})).unwrap();
        let e2 = chain.append("agent", AuditOp::Modify, "t2", json!({})).unwrap();
        let e3 = chain.append("agent", AuditOp::Execute, "t3", json!({})).unwrap();

        assert_eq!(e1.sequence, 0);
        assert_eq!(e2.sequence, 1);
        assert_eq!(e3.sequence, 2);

        // 链接检查
        assert!(e1.prev_hash.is_none());
        assert_eq!(e2.prev_hash, Some(e1.current_hash));
        assert_eq!(e3.prev_hash, Some(e2.current_hash));
    }

    #[test]
    fn audit_chain_head_returns_last_hash() {
        let (chain, _d) = chain();
        assert!(chain.audit_chain_head().unwrap().is_none());

        let e1 = chain.append("a", AuditOp::Execute, "t", json!({})).unwrap();
        assert_eq!(chain.audit_chain_head().unwrap(), Some(e1.current_hash.clone()));

        let e2 = chain.append("a", AuditOp::Modify, "t", json!({})).unwrap();
        assert_eq!(chain.audit_chain_head().unwrap(), Some(e2.current_hash.clone()));
    }

    #[test]
    fn len_returns_entry_count() {
        let (chain, _d) = chain();
        assert_eq!(chain.len().unwrap(), 0);
        chain.append("a", AuditOp::Execute, "t", json!({})).unwrap();
        chain.append("a", AuditOp::Modify, "t", json!({})).unwrap();
        assert_eq!(chain.len().unwrap(), 2);
    }

    // ─── 链校验 ───────────────────────────────────────────────────────────────

    #[test]
    fn verify_empty_chain_is_valid() {
        let (chain, _d) = chain();
        let result = chain.audit_chain_verify().unwrap();
        assert!(result.valid);
        assert_eq!(result.total_entries, 0);
    }

    #[test]
    fn verify_valid_chain_passes() {
        let (chain, _d) = chain();
        chain.append("a", AuditOp::Execute, "t1", json!({})).unwrap();
        chain.append("a", AuditOp::Modify, "t2", json!({})).unwrap();
        chain.append("a", AuditOp::Execute, "t3", json!({})).unwrap();

        let result = chain.audit_chain_verify().unwrap();
        assert!(result.valid);
        assert_eq!(result.total_entries, 3);
        assert_eq!(result.verified_entries, 3);
        assert!(result.first_broken_at.is_none());
    }

    #[test]
    fn verify_detects_tampered_entry() {
        let (chain, _d) = chain();
        chain.append("a", AuditOp::Execute, "t1", json!({"v": 1})).unwrap();
        chain.append("a", AuditOp::Modify, "t2", json!({})).unwrap();

        // 篡改第一条 entry：改 detail 但不改 hash
        let entries = chain.read_all().unwrap();
        let tampered = AuditChainEntry {
            sequence: 0,
            timestamp: entries[0].timestamp,
            operator: entries[0].operator.clone(),
            operation: entries[0].operation.clone(),
            target: entries[0].target.clone(),
            detail: json!({"v": 999}),  // 篡改
            prev_hash: None,
            current_hash: entries[0].current_hash.clone(),  // 不改 hash
        };
        let line = serde_json::to_string(&tampered).unwrap();
        std::fs::write(&chain.chain_file, format!("{line}\n")).unwrap();

        let result = chain.audit_chain_verify().unwrap();
        assert!(!result.valid);
        assert_eq!(result.first_broken_at, Some(0));
        assert!(result.error.is_some());
    }

    #[test]
    fn verify_detects_broken_link() {
        let (chain, _d) = chain();
        chain.append("a", AuditOp::Execute, "t1", json!({})).unwrap();

        // 手动写入一条 prev_hash 错误的 entry
        let fake_entry = AuditChainEntry {
            sequence: 1,
            timestamp: unix_now(),
            operator: "a".to_string(),
            operation: AuditOp::Execute,
            target: "t2".to_string(),
            detail: json!({}),
            prev_hash: Some("wrong_hash".to_string()),  // 错误的 prev_hash
            current_hash: "fake".to_string(),
        };
        let line = serde_json::to_string(&fake_entry).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&chain.chain_file)
            .unwrap();
        writeln!(file, "{line}").unwrap();

        let result = chain.audit_chain_verify().unwrap();
        assert!(!result.valid);
        assert_eq!(result.first_broken_at, Some(1));
    }

    // ─── record_rollback ──────────────────────────────────────────────────────

    #[test]
    fn record_rollback_creates_entry() {
        let (chain, _d) = chain();
        let entry = chain
            .record_rollback("scp_001", "user requested rollback", "agent-1")
            .unwrap();
        assert_eq!(entry.operation, AuditOp::Rollback);
        assert_eq!(entry.target, "scp_001");
        assert_eq!(entry.detail["reason"], "user requested rollback");
        assert_eq!(entry.detail["checkpoint_id"], "scp_001");
        assert_eq!(entry.operator, "agent-1");
    }

    #[test]
    fn record_checkpoint_save_and_restore() {
        let (chain, _d) = chain();
        let save = chain.record_checkpoint_save("scp_1", "v1", "agent").unwrap();
        assert_eq!(save.operation, AuditOp::CheckpointSave);

        let restore = chain.record_checkpoint_restore("scp_1", 42, "agent").unwrap();
        assert_eq!(restore.operation, AuditOp::CheckpointRestore);
        assert_eq!(restore.detail["entities_restored"], 42);

        let result = chain.audit_chain_verify().unwrap();
        assert!(result.valid);
        assert_eq!(result.total_entries, 2);
    }

    // ─── 查询 ─────────────────────────────────────────────────────────────────

    #[test]
    fn query_range_returns_subset() {
        let (chain, _d) = chain();
        for i in 0..5 {
            chain.append("a", AuditOp::Execute, &format!("t{i}"), json!({})).unwrap();
        }
        let subset = chain.query_range(1, 3).unwrap();
        assert_eq!(subset.len(), 3);
        assert_eq!(subset[0].sequence, 1);
        assert_eq!(subset[2].sequence, 3);
    }

    #[test]
    fn query_by_op_filters_correctly() {
        let (chain, _d) = chain();
        chain.append("a", AuditOp::Execute, "t1", json!({})).unwrap();
        chain.append("a", AuditOp::Rollback, "t2", json!({})).unwrap();
        chain.append("a", AuditOp::Execute, "t3", json!({})).unwrap();

        let execs = chain.query_by_op(&AuditOp::Execute).unwrap();
        assert_eq!(execs.len(), 2);
        let rollbacks = chain.query_by_op(&AuditOp::Rollback).unwrap();
        assert_eq!(rollbacks.len(), 1);
    }

    #[test]
    fn query_by_target_filters_correctly() {
        let (chain, _d) = chain();
        chain.append("a", AuditOp::Execute, "target-a", json!({})).unwrap();
        chain.append("a", AuditOp::Execute, "target-b", json!({})).unwrap();
        chain.append("a", AuditOp::Modify, "target-a", json!({})).unwrap();

        let results = chain.query_by_target("target-a").unwrap();
        assert_eq!(results.len(), 2);
    }

    // ─── 持久化 ───────────────────────────────────────────────────────────────

    #[test]
    fn persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let entry_id = {
            let chain = AuditChain::open(dir.path().to_path_buf());
            let entry = chain.append("a", AuditOp::Execute, "t", json!({})).unwrap();
            entry.current_hash
        };
        let chain2 = AuditChain::open(dir.path().to_path_buf());
        let entries = chain2.read_all().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].current_hash, entry_id);
    }

    #[test]
    fn empty_chain_returns_empty_vec() {
        let (chain, _d) = chain();
        let entries = chain.read_all().unwrap();
        assert!(entries.is_empty());
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn entry_serializes_to_json() {
        let entry = AuditChainEntry {
            sequence: 0,
            timestamp: 1000,
            operator: "agent".to_string(),
            operation: AuditOp::Execute,
            target: "task".to_string(),
            detail: json!({"key": "value"}),
            prev_hash: None,
            current_hash: "abc123".to_string(),
        };
        let json_str = serde_json::to_string(&entry).unwrap();
        let decoded: AuditChainEntry = serde_json::from_str(&json_str).unwrap();
        assert_eq!(decoded.sequence, 0);
        assert_eq!(decoded.operator, "agent");
        assert_eq!(decoded.operation, AuditOp::Execute);
    }

    #[test]
    fn audit_op_serializes_to_snake_case() {
        let json_str = serde_json::to_string(&AuditOp::CheckpointSave).unwrap();
        assert_eq!(json_str, "\"checkpoint_save\"");
        let json_str = serde_json::to_string(&AuditOp::Rollback).unwrap();
        assert_eq!(json_str, "\"rollback\"");
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_save_rollback_verify() {
        let (chain, _d) = chain();

        // 模拟：保存检查点 → 执行操作 → 回滚 → 验证链
        chain.record_checkpoint_save("scp_1", "before deploy", "agent").unwrap();
        chain.append("agent", AuditOp::Execute, "deploy", json!({"version": "1.0"})).unwrap();
        chain.append("agent", AuditOp::Execute, "deploy", json!({"step": "migrate"})).unwrap();
        chain.record_rollback("scp_1", "deploy failed at migrate", "agent").unwrap();
        chain.record_checkpoint_restore("scp_1", 5, "agent").unwrap();

        let result = chain.audit_chain_verify().unwrap();
        assert!(result.valid);
        assert_eq!(result.total_entries, 5);

        // 查询所有 rollback 相关
        let rollbacks = chain.query_by_op(&AuditOp::Rollback).unwrap();
        assert_eq!(rollbacks.len(), 1);
        assert_eq!(rollbacks[0].detail["reason"], "deploy failed at migrate");
    }

    #[test]
    fn append_concurrent_sequence_correct() {
        // 模拟连续追加·sequence 递增正确
        let (chain, _d) = chain();
        for i in 0..10 {
            let entry = chain.append("a", AuditOp::Execute, &format!("t{i}"), json!({})).unwrap();
            assert_eq!(entry.sequence, i);
        }
        let result = chain.audit_chain_verify().unwrap();
        assert!(result.valid);
        assert_eq!(result.total_entries, 10);
    }

    #[test]
    fn detail_with_nested_json_preserved() {
        let (chain, _d) = chain();
        let detail = json!({
            "nested": {"deep": [1, 2, {"x": "y"}]},
            "list": [1, 2, 3],
        });
        let entry = chain.append("a", AuditOp::Execute, "t", detail.clone()).unwrap();
        let entries = chain.read_all().unwrap();
        assert_eq!(entries[0].detail, detail);
    }
}
