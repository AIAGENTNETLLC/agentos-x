//! Per-endpoint 断路器:连续失败开断、cooldown 后 half-open 试探。
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State { Closed, Open, HalfOpen }

#[derive(Debug)]
struct Inner {
    state: State,
    consecutive_failures: u32,
    opened_at: Option<Instant>,
}

#[derive(Debug)]
pub struct CircuitBreaker {
    failure_threshold: u32,
    cooldown: Duration,
    inner: Mutex<Inner>,
}

impl CircuitBreaker {
    pub fn new(failure_threshold: u32, cooldown: Duration) -> Self {
        Self {
            failure_threshold,
            cooldown,
            inner: Mutex::new(Inner { state: State::Closed, consecutive_failures: 0, opened_at: None }),
        }
    }

    /// 是否放行一次请求。open 且 cooldown 已过→转 half-open 放行试探。
    pub fn allow(&self, now: Instant) -> bool {
        let mut g = self.inner.lock().unwrap();
        match g.state {
            State::Closed | State::HalfOpen => true,
            State::Open => {
                let ready = g.opened_at.map(|t| now.duration_since(t) >= self.cooldown).unwrap_or(true);
                if ready { g.state = State::HalfOpen; true } else { false }
            }
        }
    }

    pub fn record_success(&self, _now: Instant) {
        let mut g = self.inner.lock().unwrap();
        g.state = State::Closed;
        g.consecutive_failures = 0;
        g.opened_at = None;
    }

    pub fn record_failure(&self, now: Instant) {
        let mut g = self.inner.lock().unwrap();
        g.consecutive_failures += 1;
        if g.consecutive_failures >= self.failure_threshold || g.state == State::HalfOpen {
            g.state = State::Open;
            g.opened_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn opens_after_threshold_and_half_opens_after_cooldown() {
        let b = CircuitBreaker::new(3, Duration::from_secs(30));
        let t0 = Instant::now();
        assert!(b.allow(t0)); // closed 初始放行
        b.record_failure(t0); b.record_failure(t0); b.record_failure(t0); // 3 连失败
        assert!(!b.allow(t0)); // open,跳过
        assert!(!b.allow(t0 + Duration::from_secs(29))); // cooldown 未到
        assert!(b.allow(t0 + Duration::from_secs(31))); // half-open 试探放行
        b.record_success(t0 + Duration::from_secs(31)); // 成功→closed
        assert!(b.allow(t0 + Duration::from_secs(31)));
    }

    #[test]
    fn success_resets_consecutive_failures() {
        let b = CircuitBreaker::new(3, Duration::from_secs(30));
        let t0 = Instant::now();
        b.record_failure(t0); b.record_failure(t0);
        b.record_success(t0); // 重置计数
        b.record_failure(t0); b.record_failure(t0);
        assert!(b.allow(t0)); // 仅 2 连失败 < 3,仍 closed
    }
}
