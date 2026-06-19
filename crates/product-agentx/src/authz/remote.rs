//! RemoteAuthz trait + 本地 LRU cache（spec §3 + §4）。
//!
//! B3.3 阶段提供：
//! - `AuthzRequest` / `AuthzDecision` 数据结构
//! - `RemoteAuthz` trait（同步签名；B3.6 接入真实 HTTP 时再考虑 async 包装）
//! - `MockRemoteAuthz` 测试用，可预设决策序列
//! - `AuthzCache` LRU cache：sha256 3+1 元组 key + `PositiveCacheMeta` grace 状态
//!
//! 远程端点尚未 ship（spec §9.B3.1 后端工作）。本模块**不实现** HTTP client，
//! 等后端 ship 后新增 `HttpRemoteAuthz` 实现，复用本模块的 cache + decision 类型。

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::error::AuthzError;
use super::grace::PositiveCacheMeta;

/// authorize 调用的请求体（对齐 spec §3 v1.1 JSON schema）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AuthzRequest {
    pub principal_id: String,
    pub capability_id: String,
    pub target_resource: String,
    /// `None` 等同 `Some(&[])`，cache key 哈希时统一空字符串
    pub scope: Vec<String>,
}

impl AuthzRequest {
    pub fn new(
        principal_id: impl Into<String>,
        capability_id: impl Into<String>,
        target_resource: impl Into<String>,
    ) -> Self {
        Self {
            principal_id: principal_id.into(),
            capability_id: capability_id.into(),
            target_resource: target_resource.into(),
            scope: Vec::new(),
        }
    }

    pub fn with_scope(mut self, scope: Vec<String>) -> Self {
        self.scope = scope;
        self
    }

    /// 计算 cache key 哈希（spec §4 v1.1 公式）：
    /// `sha256(principal | "\x1f" | capability | "\x1f" | target_resource | "\x1f" | scope_joined)`
    ///
    /// `\x1f` (US, Unit Separator) 作为字段分隔符避免任一字段内的 `:` / `,` 误造成冲突。
    pub fn cache_key(&self) -> [u8; 32] {
        let scope_joined = self.scope.join(",");
        let mut h = Sha256::new();
        h.update(self.principal_id.as_bytes());
        h.update(b"\x1f");
        h.update(self.capability_id.as_bytes());
        h.update(b"\x1f");
        h.update(self.target_resource.as_bytes());
        h.update(b"\x1f");
        h.update(scope_joined.as_bytes());
        h.finalize().into()
    }
}

/// authorize 端点返回的 decision（spec §3 v1.1 response body）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthzDecision {
    Allow {
        ttl: Duration,
        audit_id: Option<String>,
    },
    Deny {
        reason: String,
        ttl: Duration,
        audit_id: Option<String>,
    },
}

impl AuthzDecision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    pub fn ttl(&self) -> Duration {
        match self {
            Self::Allow { ttl, .. } | Self::Deny { ttl, .. } => *ttl,
        }
    }
}

/// authorize 抽象。B3.3 stub 阶段只用 `MockRemoteAuthz`；B3.6 接 `HttpRemoteAuthz`。
///
/// **同步签名**：runtime dispatch 当前路径同步，避免引入 async-trait 依赖。
/// HTTP 实现可在内部使用 `tokio::runtime::Builder` block_on（与 platform.rs `ack_task` 同模式）。
pub trait RemoteAuthz: Send + Sync {
    /// 执行 authorize 调用。
    ///
    /// 实现要求：
    /// - 不抛 panic
    /// - 失败用 `AuthzError` 表达（HTTP 错误码、网络错、协议错）
    /// - 不写本地 cache（cache 由 `AuthzCache` 持有，调用方负责）
    fn check(&self, req: &AuthzRequest) -> Result<AuthzDecision, AuthzError>;
}

/// 测试用 `RemoteAuthz`，按预设决策列表依次返回。
///
/// 用法：
/// ```ignore
/// let mock = MockRemoteAuthz::new(vec![
///     Ok(AuthzDecision::Allow { ttl: Duration::from_secs(60), audit_id: None }),
///     Err(AuthzError::BackendUnavailable),
/// ]);
/// ```
pub struct MockRemoteAuthz {
    responses: Mutex<VecDeque<Result<AuthzDecision, AuthzError>>>,
    calls: Mutex<Vec<AuthzRequest>>,
}

impl MockRemoteAuthz {
    pub fn new(responses: Vec<Result<AuthzDecision, AuthzError>>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(responses)),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn always(decision: AuthzDecision) -> Self {
        let mut responses = VecDeque::new();
        // 重复装满；只要测试不调用超过 100 次都够用
        for _ in 0..100 {
            responses.push_back(Ok(decision.clone()));
        }
        Self {
            responses: Mutex::new(responses),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<AuthzRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl RemoteAuthz for MockRemoteAuthz {
    fn check(&self, req: &AuthzRequest) -> Result<AuthzDecision, AuthzError> {
        self.calls.lock().unwrap().push(req.clone());
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Err(AuthzError::Protocol(
                    "MockRemoteAuthz: no more pre-set responses".to_string(),
                ))
            })
    }
}

// ── LRU cache ────────────────────────────────────────────────────────────────

/// authorize 决策 LRU cache。
///
/// - key：3+1 元组 sha256 hash
/// - value：`(AuthzDecision, PositiveCacheMeta)`
/// - 容量：构造时指定，到上限按 LRU 逐出
///
/// 不用外部 `lru` crate（避免额外依赖），用 HashMap + VecDeque 手写 LRU 链表。
pub struct AuthzCache {
    capacity: usize,
    entries: HashMap<[u8; 32], (AuthzDecision, PositiveCacheMeta)>,
    /// LRU 顺序，最近用的放最后
    order: VecDeque<[u8; 32]>,
}

impl AuthzCache {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "AuthzCache capacity must be > 0");
        Self {
            capacity,
            entries: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
        }
    }

    /// 插入决策，返回被逐出的旧 key（如有）。
    pub fn insert(&mut self, key: [u8; 32], decision: AuthzDecision) -> Option<[u8; 32]> {
        let ttl = decision.ttl();
        let meta = PositiveCacheMeta::new(ttl);
        if self.entries.contains_key(&key) {
            // 已存在 → 更新值 + 移到 LRU 尾部
            self.entries.insert(key, (decision, meta));
            self.touch(&key);
            return None;
        }
        // 新 entry
        self.entries.insert(key, (decision, meta));
        self.order.push_back(key);
        if self.entries.len() > self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
                return Some(evicted);
            }
        }
        None
    }

    /// 查找决策（如有），并刷新 LRU 顺序 + grace 状态。
    ///
    /// 返回 `None` 当 key 不存在 / entry 是 `Revoked` 状态 / TTL 内的 Fresh 命中。
    /// 返回的 `&AuthzDecision` 仅当 entry 是 `Fresh`；TTL 过期但 grace 可用时
    /// **不**返回（grace 路径单独通过 `try_consume_grace` 接管）。
    pub fn lookup_fresh(&mut self, key: &[u8; 32]) -> Option<AuthzDecision> {
        let now = Instant::now();
        let entry = self.entries.get_mut(key)?;
        entry.1.refresh_state(now);
        if entry.1.is_fresh_at(now) {
            // 移到 LRU 尾部
            let decision = entry.0.clone();
            self.touch(key);
            Some(decision)
        } else {
            None
        }
    }

    /// 获取 entry 的可变引用（用于 grace 消费路径）。
    pub fn get_meta_mut(
        &mut self,
        key: &[u8; 32],
    ) -> Option<&mut (AuthzDecision, PositiveCacheMeta)> {
        self.entries.get_mut(key)
    }

    /// 标记 entry 为 revoked。返回是否找到 entry。
    pub fn mark_revoked(&mut self, key: &[u8; 32]) -> bool {
        if let Some((_, meta)) = self.entries.get_mut(key) {
            meta.mark_revoked();
            true
        } else {
            false
        }
    }

    /// 清除某 principal_id 的所有 entry（spec §4 invalidate 全清场景）。
    /// 因为 cache key 是 sha256，不能反查 principal_id；调用方应在 invalidate 时
    /// 提供原始 `AuthzRequest` 列表（或调用 `clear_all` 兜底）。
    /// **本方法不实现**——见下方 `clear_all`。
    pub fn clear_all(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn touch(&mut self, key: &[u8; 32]) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(*key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::error::AuthzError;
    use super::*;

    fn allow(ttl_secs: u64) -> AuthzDecision {
        AuthzDecision::Allow {
            ttl: Duration::from_secs(ttl_secs),
            audit_id: Some("evd_test".to_string()),
        }
    }

    fn deny(ttl_secs: u64) -> AuthzDecision {
        AuthzDecision::Deny {
            reason: "role_observer_lacks_cap".to_string(),
            ttl: Duration::from_secs(ttl_secs),
            audit_id: Some("evd_deny".to_string()),
        }
    }

    fn req(p: &str, c: &str, t: &str) -> AuthzRequest {
        AuthzRequest::new(p, c, t)
    }

    // ─── cache_key 哈希 ──────────────────────────────────────────────────────

    #[test]
    fn cache_key_deterministic_for_same_input() {
        let a = req("p1", "agentx.shell.exec", "org:a/agent:x").cache_key();
        let b = req("p1", "agentx.shell.exec", "org:a/agent:x").cache_key();
        assert_eq!(a, b);
    }

    #[test]
    fn cache_key_differs_per_principal() {
        let a = req("p1", "agentx.shell.exec", "org:a/agent:x").cache_key();
        let b = req("p2", "agentx.shell.exec", "org:a/agent:x").cache_key();
        assert_ne!(a, b);
    }

    #[test]
    fn cache_key_differs_per_target_resource() {
        let a = req("p1", "agentx.shell.exec", "org:a/agent:x").cache_key();
        let b = req("p1", "agentx.shell.exec", "org:b/agent:x").cache_key();
        assert_ne!(a, b, "spec §4: target_resource 不允许跨 fleet 共享");
    }

    #[test]
    fn cache_key_differs_per_scope() {
        let a = req("p1", "agentx.shell.exec", "org:a/agent:x")
            .with_scope(vec!["shell.exec.high_risk".to_string()])
            .cache_key();
        let b = req("p1", "agentx.shell.exec", "org:a/agent:x").cache_key();
        assert_ne!(a, b);
    }

    #[test]
    fn cache_key_uses_unit_separator_not_pipe() {
        // 用 \x1f 而不是 :/| 避免 target_resource 内含 ':' 导致冲突
        let a = req(
            "principal:p",
            "agentx.shell.exec",
            "org:o/fleet:f/agent:a",
        )
        .cache_key();
        // 同样字段不同分隔（理论不可达，但确认哈希不被字段内的 : 误差别）
        let b = req(
            "principal:p:agentx.shell.exec:org:o/fleet:f/agent:a",
            "",
            "",
        )
        .cache_key();
        assert_ne!(a, b);
    }

    // ─── MockRemoteAuthz ─────────────────────────────────────────────────────

    #[test]
    fn mock_returns_preset_responses_in_order() {
        let mock = MockRemoteAuthz::new(vec![
            Ok(allow(60)),
            Err(AuthzError::BackendUnavailable),
            Ok(deny(60)),
        ]);
        let r1 = req("p", "c", "t");
        let r2 = r1.clone();
        let r3 = r1.clone();
        assert!(mock.check(&r1).unwrap().is_allow());
        assert_eq!(
            mock.check(&r2).unwrap_err(),
            AuthzError::BackendUnavailable
        );
        assert!(!mock.check(&r3).unwrap().is_allow());
        // 调用记录
        assert_eq!(mock.calls().len(), 3);
    }

    #[test]
    fn mock_exhausted_returns_protocol_error() {
        let mock = MockRemoteAuthz::new(vec![Ok(allow(60))]);
        let r = req("p", "c", "t");
        mock.check(&r).unwrap();
        let err = mock.check(&r).unwrap_err();
        assert!(matches!(err, AuthzError::Protocol(_)));
    }

    // ─── AuthzCache ─────────────────────────────────────────────────────────

    #[test]
    fn cache_insert_and_fresh_lookup() {
        let mut cache = AuthzCache::new(4);
        let key = req("p", "c", "t").cache_key();
        cache.insert(key, allow(60));
        let hit = cache.lookup_fresh(&key);
        assert!(hit.is_some());
        assert!(hit.unwrap().is_allow());
    }

    #[test]
    fn cache_miss_returns_none() {
        let mut cache = AuthzCache::new(4);
        let key = req("p", "c", "t").cache_key();
        assert!(cache.lookup_fresh(&key).is_none());
    }

    #[test]
    fn cache_evicts_lru_when_over_capacity() {
        let mut cache = AuthzCache::new(2);
        let k1 = req("p1", "c", "t").cache_key();
        let k2 = req("p2", "c", "t").cache_key();
        let k3 = req("p3", "c", "t").cache_key();
        cache.insert(k1, allow(60));
        cache.insert(k2, allow(60));
        // touch k1 (move to MRU)
        cache.lookup_fresh(&k1);
        // insert k3 → 应逐出 k2（LRU）
        let evicted = cache.insert(k3, allow(60));
        assert_eq!(evicted, Some(k2));
        assert!(cache.lookup_fresh(&k1).is_some());
        assert!(cache.lookup_fresh(&k2).is_none());
        assert!(cache.lookup_fresh(&k3).is_some());
    }

    #[test]
    fn cache_revoked_entry_does_not_return_fresh() {
        let mut cache = AuthzCache::new(4);
        let key = req("p", "c", "t").cache_key();
        cache.insert(key, allow(60));
        cache.mark_revoked(&key);
        assert!(cache.lookup_fresh(&key).is_none());
    }

    #[test]
    fn cache_clear_all_empties() {
        let mut cache = AuthzCache::new(4);
        cache.insert(req("p1", "c", "t").cache_key(), allow(60));
        cache.insert(req("p2", "c", "t").cache_key(), allow(60));
        assert_eq!(cache.len(), 2);
        cache.clear_all();
        assert!(cache.is_empty());
    }

    #[test]
    fn cache_re_insert_updates_value_not_size() {
        let mut cache = AuthzCache::new(4);
        let key = req("p", "c", "t").cache_key();
        cache.insert(key, allow(60));
        cache.insert(key, deny(60));
        assert_eq!(cache.len(), 1);
        let hit = cache.lookup_fresh(&key).unwrap();
        assert!(!hit.is_allow());
    }

    #[test]
    #[should_panic(expected = "capacity must be > 0")]
    fn cache_zero_capacity_panics() {
        AuthzCache::new(0);
    }
}
