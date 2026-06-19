//! 机制层文件存储窄口（根目录锚定）。
//!
//! AgentX 三层依赖铁律：只有 mechanism 层准碰 `std::fs`。runtime 的状态/pidfile/回执/身份
//! 等文件读写都经此 trait，soul 与 product 编排层不直接出现 `std::fs`。所有路径相对 `root`，
//! `write` 自动建父目录；`remove` 对不存在的路径是 no-op（幂等）。

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StateStoreError {
    #[error("state store io error: {0}")]
    Io(String),
}

/// runtime 文件状态窄口。soul/product 经此读写，不直接 `std::fs`。
pub trait RuntimeStateStore: Send + Sync {
    /// 读取相对路径文本；不存在或读失败返回 `None`（调用方按缺省处理）。
    fn read_to_string(&self, rel: &Path) -> Option<String>;
    /// 写入相对路径，自动建父目录（覆盖既存）。
    fn write(&self, rel: &Path, contents: &[u8]) -> Result<(), StateStoreError>;
    /// 删除相对路径；不存在则 no-op。
    fn remove(&self, rel: &Path) -> Result<(), StateStoreError>;
    /// 相对路径是否存在。
    fn exists(&self, rel: &Path) -> bool;
    /// 列出相对目录下的条目，返回各条目的 root 相对路径（可直接回传 read_to_string）。
    /// 目录不存在/不可读返回空 Vec；顺序不保证。
    fn list_dir(&self, rel: &Path) -> Vec<PathBuf>;
    /// 解析为绝对路径（仅用于把路径回传给外部/日志/回执，不得用于绕过 trait 直接 fs）。
    fn resolve(&self, rel: &Path) -> PathBuf;
}

/// 本地文件系统实现（默认）。`root` 即 runtime 的 storage_path。
pub struct LocalFsStateStore {
    root: PathBuf,
}

impl LocalFsStateStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl RuntimeStateStore for LocalFsStateStore {
    fn read_to_string(&self, rel: &Path) -> Option<String> {
        std::fs::read_to_string(self.root.join(rel)).ok()
    }

    fn write(&self, rel: &Path, contents: &[u8]) -> Result<(), StateStoreError> {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StateStoreError::Io(e.to_string()))?;
        }
        std::fs::write(path, contents).map_err(|e| StateStoreError::Io(e.to_string()))
    }

    fn remove(&self, rel: &Path) -> Result<(), StateStoreError> {
        let path = self.root.join(rel);
        if path.exists() {
            std::fs::remove_file(path).map_err(|e| StateStoreError::Io(e.to_string()))?;
        }
        Ok(())
    }

    fn exists(&self, rel: &Path) -> bool {
        self.root.join(rel).exists()
    }

    fn list_dir(&self, rel: &Path) -> Vec<PathBuf> {
        let abs = self.root.join(rel);
        let Ok(entries) = std::fs::read_dir(&abs) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|e| {
                e.path()
                    .strip_prefix(&self.root)
                    .ok()
                    .map(|p| p.to_path_buf())
            })
            .collect()
    }

    fn resolve(&self, rel: &Path) -> PathBuf {
        self.root.join(rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> PathBuf {
        // 用 PID + 单调计数避免并发测试目录碰撞（不依赖被禁的 rand/now）。
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut p = std::env::temp_dir();
        p.push(format!("agentx-state-store-test-{}-{}", std::process::id(), n));
        p
    }

    #[test]
    fn write_creates_parent_dirs_and_read_roundtrips() {
        let store = LocalFsStateStore::new(temp_root());
        let rel = Path::new("evidence/skill_runs/r-1.json");
        assert!(!store.exists(rel));
        store.write(rel, b"{\"ok\":true}").unwrap();
        assert!(store.exists(rel));
        assert_eq!(store.read_to_string(rel).as_deref(), Some("{\"ok\":true}"));
        // 清理
        let _ = std::fs::remove_dir_all(store.root());
    }

    #[test]
    fn read_missing_returns_none() {
        let store = LocalFsStateStore::new(temp_root());
        assert_eq!(store.read_to_string(Path::new("nope.json")), None);
    }

    #[test]
    fn remove_is_idempotent() {
        let store = LocalFsStateStore::new(temp_root());
        let rel = Path::new("agentx.pid");
        // 不存在删除 = no-op
        store.remove(rel).unwrap();
        store.write(rel, b"4242").unwrap();
        assert!(store.exists(rel));
        store.remove(rel).unwrap();
        assert!(!store.exists(rel));
        let _ = std::fs::remove_dir_all(store.root());
    }

    #[test]
    fn list_dir_returns_root_relative_entries() {
        let store = LocalFsStateStore::new(temp_root());
        // 空/不存在目录返回空。
        assert!(store.list_dir(Path::new("evidence")).is_empty());
        store.write(Path::new("evidence/a.json"), b"1").unwrap();
        store.write(Path::new("evidence/b.json"), b"2").unwrap();
        let mut entries: Vec<String> = store
            .list_dir(Path::new("evidence"))
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["evidence/a.json", "evidence/b.json"]);
        // 返回的相对路径可直接回传 read_to_string。
        assert_eq!(
            store.read_to_string(Path::new("evidence/a.json")).as_deref(),
            Some("1")
        );
        let _ = std::fs::remove_dir_all(store.root());
    }

    #[test]
    fn resolve_joins_root() {
        let store = LocalFsStateStore::new("/tmp/agentx-root");
        assert_eq!(
            store.resolve(Path::new("runtime_state.json")),
            PathBuf::from("/tmp/agentx-root/runtime_state.json")
        );
    }
}
