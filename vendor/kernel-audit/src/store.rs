use kernel_contracts::AuditLogEntry;

/// 审计存储后端抽象。append 幂等（已存在 id 忽略），query 按 org + 可选 limit 过滤。
pub trait AuditStore: Send + Sync {
    fn append(&self, entry: &AuditLogEntry) -> Result<(), AuditStoreError>;
    fn query(
        &self,
        organization_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditLogEntry>, AuditStoreError>;
}

#[derive(Debug, thiserror::Error)]
pub enum AuditStoreError {
    #[error("storage error: {0}")]
    Storage(String),
}

// ─── InMemoryAuditStore ──────────────────────────────────────────────────────

use std::sync::Mutex;

use crate::AuditTrail;

pub struct InMemoryAuditStore {
    trail: Mutex<AuditTrail>,
}

impl InMemoryAuditStore {
    pub fn new() -> Self {
        Self {
            trail: Mutex::new(AuditTrail::default()),
        }
    }

    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            trail: Mutex::new(AuditTrail::with_max_entries(max_entries)),
        }
    }
}

impl Default for InMemoryAuditStore {
    fn default() -> Self {
        Self::new()
    }
}

impl AuditStore for InMemoryAuditStore {
    fn append(&self, entry: &AuditLogEntry) -> Result<(), AuditStoreError> {
        self.trail
            .lock()
            .map_err(|e| AuditStoreError::Storage(e.to_string()))?
            .push_entry(entry.clone());
        Ok(())
    }

    fn query(
        &self,
        organization_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditLogEntry>, AuditStoreError> {
        let trail = self
            .trail
            .lock()
            .map_err(|e| AuditStoreError::Storage(e.to_string()))?;
        let mut entries = trail.list(organization_id);
        entries.truncate(limit);
        Ok(entries)
    }
}
