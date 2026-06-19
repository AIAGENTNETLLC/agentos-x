//! 会议室冲突检测算法（时间重叠·纯 Rust·可脱库单测）。
//!
//! 从 EOS `persistence.rs::meeting_room_availability` / `create_meeting_room_booking`
//! 的 SQL 谓词 `start_time < $end AND end_time > $start` 提取重塑为领域算法：
//! **半开区间重叠**。两个时间段 `[a_start, a_end)`、`[b_start, b_end)` 重叠当且仅当
//! `a_start < b_end AND a_end > b_start`。
//!
//! 半开（end 排他）语义的关键边界：**首尾相接不算冲突**——`[09:00,10:00)` 与
//! `[10:00,11:00)` 可连续占用同一会议室。这与 EOS 的 SQL 谓词完全一致（`<` / `>` 严格不等）。
//!
//! 该算法既被 DB 查询层用作 WHERE 谓词（[`crate::room`]），也独立暴露给 agent 规划层
//! 做内存级预判（不必每次落库）。

use chrono::{DateTime, Utc};

/// 一个半开时间区间 `[start, end)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeRange {
    /// 起始（含）。
    pub start: DateTime<Utc>,
    /// 结束（不含·半开）。
    pub end: DateTime<Utc>,
}

/// 时间区间错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeRangeError {
    /// `end <= start`（零长或倒置区间·非法预订）。
    NonPositiveDuration,
}

impl std::fmt::Display for TimeRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonPositiveDuration => write!(f, "end time must be strictly after start time"),
        }
    }
}

impl std::error::Error for TimeRangeError {}

impl TimeRange {
    /// 构造一个有效半开区间。`end` 必须严格晚于 `start`（拒零长/倒置）。
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Self, TimeRangeError> {
        if end <= start {
            return Err(TimeRangeError::NonPositiveDuration);
        }
        Ok(Self { start, end })
    }

    /// 是否与另一个区间重叠（半开语义·首尾相接不算重叠）。
    ///
    /// `self` 与 `other` 重叠 ⟺ `self.start < other.end AND self.end > other.start`。
    /// 与 EOS SQL 谓词 `start_time < $end AND end_time > $start` 同义。
    pub fn overlaps(&self, other: &TimeRange) -> bool {
        self.start < other.end && self.end > other.start
    }
}

/// 在一批已有占用区间中，找出与目标区间冲突的全部区间（保持输入顺序）。
///
/// 用于内存级预判：agent 拿到某会议室的已确认/待定预订列表后，无需落库即可判断新预订是否冲突。
/// DB 层的真实冲突检测见 [`crate::room::CalendarStore::meeting_room_availability`]（同语义·带 status 过滤）。
pub fn find_conflicts<'a>(target: &TimeRange, existing: &'a [TimeRange]) -> Vec<&'a TimeRange> {
    existing.iter().filter(|r| target.overlaps(r)).collect()
}

/// 目标区间在给定占用列表中是否可用（无任何重叠）。
pub fn is_available(target: &TimeRange, existing: &[TimeRange]) -> bool {
    find_conflicts(target, existing).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 15, h, m, 0).unwrap()
    }

    fn r(h0: u32, m0: u32, h1: u32, m1: u32) -> TimeRange {
        TimeRange::new(t(h0, m0), t(h1, m1)).unwrap()
    }

    #[test]
    fn new_rejects_zero_and_inverted_range() {
        assert_eq!(
            TimeRange::new(t(10, 0), t(10, 0)).unwrap_err(),
            TimeRangeError::NonPositiveDuration
        );
        assert_eq!(
            TimeRange::new(t(11, 0), t(10, 0)).unwrap_err(),
            TimeRangeError::NonPositiveDuration
        );
        assert!(TimeRange::new(t(10, 0), t(10, 1)).is_ok());
    }

    #[test]
    fn touching_edges_do_not_overlap() {
        // 半开区间关键边界：[09:00,10:00) 与 [10:00,11:00) 首尾相接 → 不冲突。
        let a = r(9, 0, 10, 0);
        let b = r(10, 0, 11, 0);
        assert!(!a.overlaps(&b));
        assert!(!b.overlaps(&a));
    }

    #[test]
    fn partial_overlap_detected_both_directions() {
        // [09:00,10:30) 与 [10:00,11:00) 部分重叠 [10:00,10:30)。
        let a = r(9, 0, 10, 30);
        let b = r(10, 0, 11, 0);
        assert!(a.overlaps(&b));
        assert!(b.overlaps(&a)); // 对称
    }

    #[test]
    fn full_containment_detected() {
        // [09:00,12:00) 完整包含 [10:00,11:00)。
        let outer = r(9, 0, 12, 0);
        let inner = r(10, 0, 11, 0);
        assert!(outer.overlaps(&inner));
        assert!(inner.overlaps(&outer));
    }

    #[test]
    fn identical_ranges_overlap() {
        let a = r(9, 0, 10, 0);
        assert!(a.overlaps(&a.clone()));
    }

    #[test]
    fn one_minute_overlap_at_boundary() {
        // [09:00,10:01) 与 [10:00,11:00) 重叠 1 分钟 → 冲突（验证严格不等的临界）。
        let a = r(9, 0, 10, 1);
        let b = r(10, 0, 11, 0);
        assert!(a.overlaps(&b));
    }

    #[test]
    fn disjoint_ranges_no_overlap() {
        let a = r(9, 0, 9, 30);
        let b = r(10, 0, 11, 0);
        assert!(!a.overlaps(&b));
        assert!(!b.overlaps(&a));
    }

    #[test]
    fn find_conflicts_keeps_only_overlapping() {
        let target = r(10, 0, 11, 0);
        let existing = vec![
            r(9, 0, 10, 0),   // 相接·不冲突
            r(10, 30, 11, 30), // 部分重叠·冲突
            r(11, 0, 12, 0),   // 相接·不冲突
            r(9, 0, 13, 0),    // 完整包含·冲突
        ];
        let conflicts = find_conflicts(&target, &existing);
        assert_eq!(conflicts.len(), 2);
        assert!(conflicts.contains(&&existing[1]));
        assert!(conflicts.contains(&&existing[3]));
        assert!(!is_available(&target, &existing));
    }

    #[test]
    fn is_available_when_only_touching() {
        let target = r(10, 0, 11, 0);
        let existing = vec![r(9, 0, 10, 0), r(11, 0, 12, 0)];
        assert!(is_available(&target, &existing));
        assert!(find_conflicts(&target, &existing).is_empty());
    }

    #[test]
    fn is_available_empty_existing() {
        assert!(is_available(&r(10, 0, 11, 0), &[]));
    }
}
