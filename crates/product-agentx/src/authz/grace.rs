//! Fail-closed + 503 grace 策略（spec §5 v1.1）。
//!
//! 设计要点：
//! - 默认 fail-closed：任何 authorize 失败 → deny
//! - 仅 503/Network 错误允许 grace：复用上次同 cache key 的 positive cache 一次
//! - grace 一旦用过 → 失效，下次仍 503 强制 deny
//! - 收到 `principal_revoked` invalidate → 立即清 positive cache，不允许任何 grace
//! - `AGENTX_AUTHZ_GRACE_SECONDS` env：默认 0，max 900（v1.1 spec §5）

use std::time::{Duration, Instant};

use super::error::AuthzError;

/// 来自 spec §5 v1.1 的 grace 配置硬上限。
pub const GRACE_SECONDS_HARD_MAX: u64 = 900;

/// 纯函数：解析任意字符串到 grace seconds，clamp 到 `[0, GRACE_SECONDS_HARD_MAX]`。
///
/// - None / 空白 / 解析失败 → 0（pure fail-closed）
/// - 超过 900 → clamp 到 900
///
/// 与 env reading 分离便于并行单测（多测试共用 env var 会互相干扰）。
pub fn parse_grace_seconds(raw: Option<&str>) -> u64 {
    let raw = match raw {
        Some(v) if !v.trim().is_empty() => v.trim(),
        _ => return 0,
    };
    let parsed: u64 = match raw.parse() {
        Ok(n) => n,
        Err(_) => {
            tracing::warn!(
                target = "agentx.authz",
                value = %raw,
                "AGENTX_AUTHZ_GRACE_SECONDS not a non-negative integer, falling back to 0",
            );
            return 0;
        }
    };
    if parsed > GRACE_SECONDS_HARD_MAX {
        tracing::warn!(
            target = "agentx.authz",
            requested = parsed,
            max = GRACE_SECONDS_HARD_MAX,
            "AGENTX_AUTHZ_GRACE_SECONDS exceeds hard max, clamping",
        );
        return GRACE_SECONDS_HARD_MAX;
    }
    parsed
}

/// 从 `AGENTX_AUTHZ_GRACE_SECONDS` env 读取的 grace 配置（生产入口）。
pub fn read_grace_seconds_from_env() -> u64 {
    parse_grace_seconds(std::env::var("AGENTX_AUTHZ_GRACE_SECONDS").ok().as_deref())
}

/// 单条 positive cache entry 的 grace 状态机。
///
/// 状态：
/// - `Fresh`：未到 TTL，正常复用
/// - `Stale + GraceAvailable`：过 TTL 但允许 grace 复用一次
/// - `Stale + GraceConsumed`：grace 已用过，必须重查或 deny
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraceState {
    /// cache 在 TTL 内，正常使用
    Fresh,
    /// cache 过 TTL，但还未被 503 grace 消费过；若下次拿到 503 + 在 grace 窗内 → 可复用
    GraceAvailable,
    /// grace 已用过 → 下次 503 也不复用，强制 deny
    GraceConsumed,
    /// principal_revoked invalidate 后立即转此态，永久不复用
    Revoked,
}

/// Positive cache 条目元数据（实际 cache value 由 B3.3 的 LRU 持有）。
#[derive(Debug, Clone)]
pub struct PositiveCacheMeta {
    /// 服务端返回的 ttl_seconds 起算点
    pub cached_at: Instant,
    /// 服务端返回的 ttl_seconds（strict）
    pub ttl: Duration,
    /// 当前 grace 状态
    pub state: GraceState,
}

impl PositiveCacheMeta {
    pub fn new(ttl: Duration) -> Self {
        Self {
            cached_at: Instant::now(),
            ttl,
            state: GraceState::Fresh,
        }
    }

    /// 判断当前条目是否仍在 fresh window 内。
    pub fn is_fresh_at(&self, now: Instant) -> bool {
        matches!(self.state, GraceState::Fresh) && now.duration_since(self.cached_at) < self.ttl
    }

    /// TTL 到期后自动从 Fresh 转 GraceAvailable（如果还没被显式 revoke）。
    /// 调用时机：每次 lookup cache 时先调本方法刷新状态。
    pub fn refresh_state(&mut self, now: Instant) {
        if matches!(self.state, GraceState::Fresh)
            && now.duration_since(self.cached_at) >= self.ttl
        {
            self.state = GraceState::GraceAvailable;
        }
    }

    /// 收到 503 时调用：如果当前是 `GraceAvailable` 且 grace 窗未过，返回 true（可复用）+ 转 `GraceConsumed`；
    /// 其他状态返回 false。
    pub fn try_consume_grace(
        &mut self,
        now: Instant,
        grace_seconds: u64,
        error: &AuthzError,
    ) -> bool {
        if !error.allows_grace() {
            return false;
        }
        if grace_seconds == 0 {
            return false;
        }
        if !matches!(self.state, GraceState::GraceAvailable) {
            return false;
        }
        let age_since_stale = now.duration_since(self.cached_at);
        // 总 age 必须 ≤ ttl + grace_seconds
        if age_since_stale > self.ttl + Duration::from_secs(grace_seconds) {
            return false;
        }
        self.state = GraceState::GraceConsumed;
        true
    }

    /// 标记为 revoked（principal_revoked invalidate 或显式 retire）。
    /// 后续 lookup 永远不复用。
    pub fn mark_revoked(&mut self) {
        self.state = GraceState::Revoked;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entry(ttl_secs: u64) -> PositiveCacheMeta {
        PositiveCacheMeta::new(Duration::from_secs(ttl_secs))
    }

    #[test]
    fn parse_default_zero_when_none() {
        assert_eq!(parse_grace_seconds(None), 0);
    }

    #[test]
    fn parse_default_zero_when_empty_or_whitespace() {
        assert_eq!(parse_grace_seconds(Some("")), 0);
        assert_eq!(parse_grace_seconds(Some("   ")), 0);
    }

    #[test]
    fn parse_valid_value() {
        assert_eq!(parse_grace_seconds(Some("120")), 120);
        assert_eq!(parse_grace_seconds(Some("  60  ")), 60);
    }

    #[test]
    fn parse_clamps_to_hard_max_900() {
        assert_eq!(
            parse_grace_seconds(Some("10000")),
            GRACE_SECONDS_HARD_MAX
        );
        assert_eq!(parse_grace_seconds(Some("901")), GRACE_SECONDS_HARD_MAX);
        assert_eq!(parse_grace_seconds(Some("900")), 900);
        assert_eq!(GRACE_SECONDS_HARD_MAX, 900); // v1.1 spec §5
    }

    #[test]
    fn parse_invalid_value_falls_back_to_zero() {
        assert_eq!(parse_grace_seconds(Some("not-a-number")), 0);
        assert_eq!(parse_grace_seconds(Some("-1")), 0); // u64 不接受负数
        assert_eq!(parse_grace_seconds(Some("60s")), 0); // 必须是纯整数
    }

    #[test]
    fn fresh_entry_in_ttl_is_fresh() {
        let entry = make_entry(60);
        assert!(entry.is_fresh_at(entry.cached_at));
        assert!(entry.is_fresh_at(entry.cached_at + Duration::from_secs(30)));
    }

    #[test]
    fn refresh_state_transitions_fresh_to_grace_available() {
        let mut entry = make_entry(10);
        let past_ttl = entry.cached_at + Duration::from_secs(15);
        entry.refresh_state(past_ttl);
        assert_eq!(entry.state, GraceState::GraceAvailable);
    }

    #[test]
    fn consume_grace_succeeds_on_503_within_grace_window() {
        let mut entry = make_entry(10);
        // 模拟 TTL 已过
        entry.state = GraceState::GraceAvailable;
        let now = entry.cached_at + Duration::from_secs(15); // 5s past TTL
        let consumed = entry.try_consume_grace(now, 60, &AuthzError::BackendUnavailable);
        assert!(consumed);
        assert_eq!(entry.state, GraceState::GraceConsumed);
    }

    #[test]
    fn consume_grace_rejects_when_already_consumed() {
        let mut entry = make_entry(10);
        entry.state = GraceState::GraceConsumed;
        let now = entry.cached_at + Duration::from_secs(15);
        let consumed = entry.try_consume_grace(now, 60, &AuthzError::BackendUnavailable);
        assert!(!consumed);
        assert_eq!(entry.state, GraceState::GraceConsumed);
    }

    #[test]
    fn consume_grace_rejects_for_non_503_errors() {
        let mut entry = make_entry(10);
        entry.state = GraceState::GraceAvailable;
        let now = entry.cached_at + Duration::from_secs(15);
        // 401 / 403 / 404 / 422 全不允许 grace
        assert!(!entry.try_consume_grace(now, 60, &AuthzError::PrincipalUnauthenticated));
        assert!(!entry.try_consume_grace(now, 60, &AuthzError::PrincipalRevoked));
        assert!(!entry.try_consume_grace(now, 60, &AuthzError::PrincipalNotFound));
        assert!(!entry.try_consume_grace(now, 60, &AuthzError::InvalidCapabilityId));
        // 协议错也不允许 grace（说明对端实现错误，重试无用）
        assert!(
            !entry.try_consume_grace(now, 60, &AuthzError::Protocol("bad".to_string()))
        );
        // 状态保持 GraceAvailable（只有 503 / Network 才会消费）
        assert_eq!(entry.state, GraceState::GraceAvailable);
    }

    #[test]
    fn consume_grace_accepts_network_error_as_503_equivalent() {
        let mut entry = make_entry(10);
        entry.state = GraceState::GraceAvailable;
        let now = entry.cached_at + Duration::from_secs(15);
        let consumed = entry.try_consume_grace(
            now,
            60,
            &AuthzError::Network("connection refused".to_string()),
        );
        assert!(consumed);
    }

    #[test]
    fn consume_grace_rejects_when_grace_window_exceeded() {
        let mut entry = make_entry(10);
        entry.state = GraceState::GraceAvailable;
        // TTL=10s, grace=60s → 总窗口 70s。在 100s 后请求应被拒。
        let now = entry.cached_at + Duration::from_secs(100);
        let consumed = entry.try_consume_grace(now, 60, &AuthzError::BackendUnavailable);
        assert!(!consumed);
    }

    #[test]
    fn consume_grace_rejects_when_grace_seconds_is_zero() {
        let mut entry = make_entry(10);
        entry.state = GraceState::GraceAvailable;
        let now = entry.cached_at + Duration::from_secs(15);
        // default fail-closed (grace=0) → 即使 503 也不复用
        let consumed = entry.try_consume_grace(now, 0, &AuthzError::BackendUnavailable);
        assert!(!consumed);
    }

    #[test]
    fn mark_revoked_disables_all_grace() {
        let mut entry = make_entry(10);
        entry.mark_revoked();
        let now = entry.cached_at + Duration::from_secs(15);
        let consumed = entry.try_consume_grace(now, 600, &AuthzError::BackendUnavailable);
        assert!(!consumed);
        assert_eq!(entry.state, GraceState::Revoked);
        // refresh_state 不能把 Revoked 状态改回去
        entry.refresh_state(now);
        assert_eq!(entry.state, GraceState::Revoked);
    }

    #[test]
    fn revoked_entry_is_not_fresh_even_within_ttl() {
        let mut entry = make_entry(60);
        entry.mark_revoked();
        assert!(!entry.is_fresh_at(entry.cached_at));
    }
}
