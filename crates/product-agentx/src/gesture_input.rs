//! T-NL-3：手势输入通道（Wave 7 · 多模态输入·P3 可选）。
//!
//! 摄像头捕捉手势，识别为操作意图。
//!
//! ## 工具族 `gesture.*`
//! | 工具 | 功能 |
//! |---|---|
//! | `gesture.recognize` | 识别当前手势 |
//! | `gesture.calibrate` | 校准手势基线 |
//! | `gesture.list_gestures` | 列出可识别手势 |
//!
//! ## 实现策略
//! - 基于 camera_manager（已有）+ MediaPipe/OpenCV
//! - 预置 5-10 个常用手势（指点/滑动/捏合/张开/握拳）
//! - 手势 → Intent 映射表

use crate::intent_parser::{Intent, IntentAction, Entity, IntentParser};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// 手势识别错误。
#[derive(Debug, thiserror::Error)]
pub enum GestureError {
    #[error("camera not available")]
    CameraNotAvailable,
    #[error("no gesture detected")]
    NoGestureDetected,
    #[error("unknown gesture: {0}")]
    UnknownGesture(String),
    #[error("calibration required")]
    CalibrationRequired,
    #[error("recognition failed: {0}")]
    RecognitionFailed(String),
}

/// 手势类型。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    Point,
    SwipeLeft,
    SwipeRight,
    SwipeUp,
    SwipeDown,
    Pinch,
    Spread,
    Fist,
    OpenPalm,
    ThumbsUp,
    ThumbsDown,
    Unknown,
}

impl Gesture {
    pub fn as_str(&self) -> &'static str {
        match self {
            Gesture::Point => "point",
            Gesture::SwipeLeft => "swipe_left",
            Gesture::SwipeRight => "swipe_right",
            Gesture::SwipeUp => "swipe_up",
            Gesture::SwipeDown => "swipe_down",
            Gesture::Pinch => "pinch",
            Gesture::Spread => "spread",
            Gesture::Fist => "fist",
            Gesture::OpenPalm => "open_palm",
            Gesture::ThumbsUp => "thumbs_up",
            Gesture::ThumbsDown => "thumbs_down",
            Gesture::Unknown => "unknown",
        }
    }

    /// 列出所有已知手势。
    pub fn all_known() -> Vec<Gesture> {
        vec![
            Gesture::Point,
            Gesture::SwipeLeft,
            Gesture::SwipeRight,
            Gesture::SwipeUp,
            Gesture::SwipeDown,
            Gesture::Pinch,
            Gesture::Spread,
            Gesture::Fist,
            Gesture::OpenPalm,
            Gesture::ThumbsUp,
            Gesture::ThumbsDown,
        ]
    }

    /// 从字符串解析手势（与 `as_str` 对应·未知字符串返回 `Gesture::Unknown`）。
    pub fn from_str(s: &str) -> Option<Gesture> {
        match s.to_lowercase().as_str() {
            "point" => Some(Gesture::Point),
            "swipe_left" | "swipeleft" => Some(Gesture::SwipeLeft),
            "swipe_right" | "swiperight" => Some(Gesture::SwipeRight),
            "swipe_up" | "swipeup" => Some(Gesture::SwipeUp),
            "swipe_down" | "swipedown" => Some(Gesture::SwipeDown),
            "pinch" => Some(Gesture::Pinch),
            "spread" => Some(Gesture::Spread),
            "fist" => Some(Gesture::Fist),
            "open_palm" | "openpalm" => Some(Gesture::OpenPalm),
            "thumbs_up" | "thumbsup" => Some(Gesture::ThumbsUp),
            "thumbs_down" | "thumbsdown" => Some(Gesture::ThumbsDown),
            "unknown" => Some(Gesture::Unknown),
            _ => None,
        }
    }
}

/// 手势识别结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GestureResult {
    pub gesture: Gesture,
    pub confidence: f32,
    pub timestamp: u64,
    pub bounding_box: Option<BoundingBox>,
}

/// 边界框。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// 校准基线。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationBaseline {
    pub gesture: Gesture,
    pub samples: Vec<BoundingBox>,
    pub calibrated_at: u64,
}

/// 手势 → 意图映射规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GestureMapping {
    pub gesture: Gesture,
    pub action: IntentAction,
    pub entity: Entity,
    pub description: String,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 默认手势映射表。
pub fn default_gesture_mappings() -> Vec<GestureMapping> {
    vec![
        GestureMapping {
            gesture: Gesture::Point,
            action: IntentAction::Select,
            entity: Entity::Unknown,
            description: "选择/指向目标".to_string(),
        },
        GestureMapping {
            gesture: Gesture::SwipeLeft,
            action: IntentAction::Navigate,
            entity: Entity::Unknown,
            description: "向左导航".to_string(),
        },
        GestureMapping {
            gesture: Gesture::SwipeRight,
            action: IntentAction::Navigate,
            entity: Entity::Unknown,
            description: "向右导航".to_string(),
        },
        GestureMapping {
            gesture: Gesture::SwipeUp,
            action: IntentAction::Navigate,
            entity: Entity::Unknown,
            description: "向上导航/滚动".to_string(),
        },
        GestureMapping {
            gesture: Gesture::SwipeDown,
            action: IntentAction::Navigate,
            entity: Entity::Unknown,
            description: "向下导航/滚动".to_string(),
        },
        GestureMapping {
            gesture: Gesture::Pinch,
            action: IntentAction::Zoom,
            entity: Entity::Unknown,
            description: "缩小".to_string(),
        },
        GestureMapping {
            gesture: Gesture::Spread,
            action: IntentAction::Zoom,
            entity: Entity::Unknown,
            description: "放大".to_string(),
        },
        GestureMapping {
            gesture: Gesture::Fist,
            action: IntentAction::Cancel,
            entity: Entity::Unknown,
            description: "取消/关闭".to_string(),
        },
        GestureMapping {
            gesture: Gesture::OpenPalm,
            action: IntentAction::Stop,
            entity: Entity::Unknown,
            description: "停止".to_string(),
        },
        GestureMapping {
            gesture: Gesture::ThumbsUp,
            action: IntentAction::Approve,
            entity: Entity::Unknown,
            description: "确认/批准".to_string(),
        },
        GestureMapping {
            gesture: Gesture::ThumbsDown,
            action: IntentAction::Reject,
            entity: Entity::Unknown,
            description: "拒绝/否定".to_string(),
        },
    ]
}

// ══════════════════════════════════════════════════════════════════════════════
// GestureInput
// ══════════════════════════════════════════════════════════════════════════════

/// 手势输入管理器。
#[derive(Debug, Clone)]
pub struct GestureInput {
    inner: Arc<Mutex<GestureInputInner>>,
    intent_parser: IntentParser,
}

#[derive(Debug)]
struct GestureInputInner {
    mappings: HashMap<Gesture, GestureMapping>,
    baselines: HashMap<Gesture, CalibrationBaseline>,
    history: Vec<GestureResult>,
    is_calibrated: bool,
}

impl Default for GestureInput {
    fn default() -> Self {
        Self::new()
    }
}

impl GestureInput {
    pub fn new() -> Self {
        let mut mappings = HashMap::new();
        for m in default_gesture_mappings() {
            mappings.insert(m.gesture.clone(), m);
        }
        Self {
            inner: Arc::new(Mutex::new(GestureInputInner {
                mappings,
                baselines: HashMap::new(),
                history: Vec::new(),
                is_calibrated: false,
            })),
            intent_parser: IntentParser::new(),
        }
    }

    pub fn with_intent_parser(intent_parser: IntentParser) -> Self {
        let mut mappings = HashMap::new();
        for m in default_gesture_mappings() {
            mappings.insert(m.gesture.clone(), m);
        }
        Self {
            inner: Arc::new(Mutex::new(GestureInputInner {
                mappings,
                baselines: HashMap::new(),
                history: Vec::new(),
                is_calibrated: false,
            })),
            intent_parser,
        }
    }

    /// 列出所有可识别手势。
    pub fn list_gestures(&self) -> Vec<GestureMapping> {
        tracing::debug!("list_gestures: listing gestures");
        let inner = self.inner.lock().unwrap();
        let mappings: Vec<GestureMapping> = inner.mappings.values().cloned().collect();
        tracing::debug!(count = mappings.len(), "list_gestures: gestures listed");
        mappings
    }

    /// 识别手势（模拟·实际需 camera_manager + MediaPipe）。
    ///
    /// **注意**：测试环境无摄像头·返回 NoGestureDetected。
    pub fn recognize(&self) -> Result<GestureResult, GestureError> {
        tracing::debug!("recognize: recognizing gesture");
        // 实际实现应调用 camera_manager 捕获帧 + MediaPipe 识别
        // 这里只做框架
        let result = GestureResult {
            gesture: Gesture::Unknown,
            confidence: 0.0,
            timestamp: unix_now(),
            bounding_box: None,
        };
        tracing::info!(gesture = ?result.gesture, confidence = result.confidence, "recognize: gesture recognized");
        let e = GestureError::NoGestureDetected;
        tracing::warn!(error = %e, "recognize: failed");
        Err(e)
    }

    /// 从给定手势结果解析意图。
    pub fn gesture_to_intent(&self, result: &GestureResult) -> Result<Intent, GestureError> {
        tracing::debug!(gesture = ?result.gesture, "gesture_to_intent: resolving intent");
        let inner = self.inner.lock().unwrap();
        let mapping = inner
            .mappings
            .get(&result.gesture)
            .ok_or_else(|| GestureError::UnknownGesture(result.gesture.as_str().to_string()))
            .map_err(|e| {
                tracing::warn!(error = %e, "gesture_to_intent: failed");
                e
            })?;

        let mut intent = Intent::new(mapping.action.clone(), mapping.entity.clone(), &mapping.description);
        intent.confidence = result.confidence;
        intent.needs_clarification = result.confidence < 0.7;
        tracing::debug!(action = ?intent.action, "gesture_to_intent: intent resolved");
        Ok(intent)
    }

    /// 校准手势基线。
    pub fn calibrate(
        &self,
        gesture: Gesture,
        samples: Vec<BoundingBox>,
    ) -> Result<CalibrationBaseline, GestureError> {
        if samples.is_empty() {
            return Err(GestureError::RecognitionFailed(
                "no samples provided".to_string(),
            ));
        }
        let mut inner = self.inner.lock().unwrap();
        let baseline = CalibrationBaseline {
            gesture: gesture.clone(),
            samples,
            calibrated_at: unix_now(),
        };
        inner.baselines.insert(gesture, baseline.clone());

        // 标记已校准（至少有一个基线）
        inner.is_calibrated = true;

        Ok(baseline)
    }

    /// 检查是否已校准。
    pub fn is_calibrated(&self) -> bool {
        self.inner.lock().unwrap().is_calibrated
    }

    /// 获取校准基线。
    pub fn get_baseline(&self, gesture: &Gesture) -> Option<CalibrationBaseline> {
        self.inner.lock().unwrap().baselines.get(gesture).cloned()
    }

    /// 添加自定义手势映射。
    pub fn add_mapping(&self, mapping: GestureMapping) {
        let mut inner = self.inner.lock().unwrap();
        inner.mappings.insert(mapping.gesture.clone(), mapping);
    }

    /// 移除手势映射。
    pub fn remove_mapping(&self, gesture: &Gesture) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.mappings.remove(gesture).is_some()
    }

    /// 记录手势历史。
    pub fn record_gesture(&self, result: GestureResult) {
        let mut inner = self.inner.lock().unwrap();
        inner.history.push(result);
        // 保留最近 100 条
        if inner.history.len() > 100 {
            inner.history.remove(0);
        }
    }

    /// 获取手势历史。
    pub fn get_history(&self, limit: Option<usize>) -> Vec<GestureResult> {
        let inner = self.inner.lock().unwrap();
        match limit {
            Some(n) => inner.history.iter().rev().take(n).cloned().collect(),
            None => inner.history.clone(),
        }
    }

    /// 清除历史。
    pub fn clear_history(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.history.clear();
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn make_gesture_result(gesture: Gesture, confidence: f32) -> GestureResult {
        GestureResult {
            gesture,
            confidence,
            timestamp: unix_now(),
            bounding_box: Some(BoundingBox {
                x: 0.1,
                y: 0.2,
                width: 0.5,
                height: 0.6,
            }),
        }
    }

    // ─── Gesture ──────────────────────────────────────────────────────────────

    #[test]
    fn gesture_as_str() {
        assert_eq!(Gesture::Point.as_str(), "point");
        assert_eq!(Gesture::SwipeLeft.as_str(), "swipe_left");
        assert_eq!(Gesture::ThumbsUp.as_str(), "thumbs_up");
        assert_eq!(Gesture::Unknown.as_str(), "unknown");
    }

    #[test]
    fn gesture_all_known_has_11() {
        let all = Gesture::all_known();
        assert_eq!(all.len(), 11);
    }

    #[test]
    fn gesture_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&Gesture::SwipeLeft).unwrap(),
            "\"swipe_left\""
        );
        assert_eq!(
            serde_json::to_string(&Gesture::ThumbsUp).unwrap(),
            "\"thumbs_up\""
        );
    }

    // ─── 默认映射 ─────────────────────────────────────────────────────────────

    #[test]
    fn default_mappings_cover_all_gestures() {
        let mappings = default_gesture_mappings();
        let mapped_gestures: Vec<Gesture> = mappings.iter().map(|m| m.gesture.clone()).collect();
        for g in Gesture::all_known() {
            assert!(mapped_gestures.contains(&g), "missing mapping for {:?}", g);
        }
    }

    #[test]
    fn thumbs_up_maps_to_approve() {
        let mappings = default_gesture_mappings();
        let tu = mappings.iter().find(|m| m.gesture == Gesture::ThumbsUp).unwrap();
        assert_eq!(tu.action, IntentAction::Approve);
    }

    #[test]
    fn thumbs_down_maps_to_reject() {
        let mappings = default_gesture_mappings();
        let td = mappings.iter().find(|m| m.gesture == Gesture::ThumbsDown).unwrap();
        assert_eq!(td.action, IntentAction::Reject);
    }

    #[test]
    fn fist_maps_to_cancel() {
        let mappings = default_gesture_mappings();
        let fist = mappings.iter().find(|m| m.gesture == Gesture::Fist).unwrap();
        assert_eq!(fist.action, IntentAction::Cancel);
    }

    #[test]
    fn pinch_maps_to_zoom() {
        let mappings = default_gesture_mappings();
        let pinch = mappings.iter().find(|m| m.gesture == Gesture::Pinch).unwrap();
        assert_eq!(pinch.action, IntentAction::Zoom);
    }

    // ─── GestureInput 基础 ────────────────────────────────────────────────────

    #[test]
    fn new_has_default_mappings() {
        let input = GestureInput::new();
        let gestures = input.list_gestures();
        assert!(gestures.len() >= 11);
    }

    #[test]
    fn add_custom_mapping() {
        let input = GestureInput::new();
        let before = input.list_gestures().len();
        input.add_mapping(GestureMapping {
            gesture: Gesture::Point,
            action: IntentAction::Execute,
            entity: Entity::System,
            description: "custom".to_string(),
        });
        // Point 已有默认映射·会被覆盖·数量不变
        let after = input.list_gestures().len();
        assert_eq!(after, before);
    }

    #[test]
    fn remove_mapping() {
        let input = GestureInput::new();
        let before = input.list_gestures().len();
        assert!(input.remove_mapping(&Gesture::Point));
        let after = input.list_gestures().len();
        assert_eq!(after, before - 1);
    }

    // ─── gesture_to_intent ────────────────────────────────────────────────────

    #[test]
    fn gesture_to_intent_thumbs_up() {
        let input = GestureInput::new();
        let result = make_gesture_result(Gesture::ThumbsUp, 0.9);
        let intent = input.gesture_to_intent(&result).unwrap();
        assert_eq!(intent.action, IntentAction::Approve);
        assert_eq!(intent.confidence, 0.9);
        assert!(!intent.needs_clarification);
    }

    #[test]
    fn gesture_to_intent_low_confidence_needs_clarification() {
        let input = GestureInput::new();
        let result = make_gesture_result(Gesture::ThumbsUp, 0.5);
        let intent = input.gesture_to_intent(&result).unwrap();
        assert!(intent.needs_clarification);
    }

    #[test]
    fn gesture_to_intent_unknown_fails() {
        let input = GestureInput::new();
        let result = make_gesture_result(Gesture::Unknown, 0.5);
        // Unknown 有默认映射·不会 fail
        // 先移除映射测试
        input.remove_mapping(&Gesture::Unknown);
        assert!(input.gesture_to_intent(&result).is_err());
    }

    #[test]
    fn gesture_to_intent_all_mapped() {
        let input = GestureInput::new();
        for gesture in Gesture::all_known() {
            let result = make_gesture_result(gesture.clone(), 0.8);
            let intent = input.gesture_to_intent(&result);
            assert!(intent.is_ok(), "failed for gesture {:?}", gesture);
        }
    }

    // ─── 校准 ─────────────────────────────────────────────────────────────────

    #[test]
    fn calibrate_sets_baseline() {
        let input = GestureInput::new();
        assert!(!input.is_calibrated());

        let baseline = input
            .calibrate(
                Gesture::Point,
                vec![BoundingBox {
                    x: 0.1,
                    y: 0.2,
                    width: 0.5,
                    height: 0.5,
                }],
            )
            .unwrap();

        assert_eq!(baseline.gesture, Gesture::Point);
        assert!(input.is_calibrated());
        assert!(input.get_baseline(&Gesture::Point).is_some());
    }

    #[test]
    fn calibrate_empty_samples_fails() {
        let input = GestureInput::new();
        assert!(input.calibrate(Gesture::Point, vec![]).is_err());
    }

    #[test]
    fn calibrate_multiple_gestures() {
        let input = GestureInput::new();
        input
            .calibrate(Gesture::Point, vec![BoundingBox {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }])
            .unwrap();
        input
            .calibrate(Gesture::Fist, vec![BoundingBox {
                x: 0.0,
                y: 0.0,
                width: 0.8,
                height: 0.8,
            }])
            .unwrap();

        assert!(input.get_baseline(&Gesture::Point).is_some());
        assert!(input.get_baseline(&Gesture::Fist).is_some());
    }

    // ─── 历史记录 ─────────────────────────────────────────────────────────────

    #[test]
    fn record_and_get_history() {
        let input = GestureInput::new();
        input.record_gesture(make_gesture_result(Gesture::Point, 0.9));
        input.record_gesture(make_gesture_result(Gesture::Fist, 0.8));

        let history = input.get_history(None);
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn get_history_with_limit() {
        let input = GestureInput::new();
        for _ in 0..10 {
            input.record_gesture(make_gesture_result(Gesture::Point, 0.9));
        }
        let limited = input.get_history(Some(5));
        assert_eq!(limited.len(), 5);
    }

    #[test]
    fn clear_history() {
        let input = GestureInput::new();
        input.record_gesture(make_gesture_result(Gesture::Point, 0.9));
        input.clear_history();
        assert!(input.get_history(None).is_empty());
    }

    #[test]
    fn history_capped_at_100() {
        let input = GestureInput::new();
        for _ in 0..150 {
            input.record_gesture(make_gesture_result(Gesture::Point, 0.9));
        }
        let history = input.get_history(None);
        assert_eq!(history.len(), 100);
    }

    // ─── 序列化 ───────────────────────────────────────────────────────────────

    #[test]
    fn gesture_result_serializes() {
        let result = make_gesture_result(Gesture::ThumbsUp, 0.95);
        let json = serde_json::to_string(&result).unwrap();
        let decoded: GestureResult = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.gesture, Gesture::ThumbsUp);
        assert_eq!(decoded.confidence, 0.95);
    }

    #[test]
    fn gesture_mapping_serializes() {
        let mapping = GestureMapping {
            gesture: Gesture::Point,
            action: IntentAction::Select,
            entity: Entity::Unknown,
            description: "test".to_string(),
        };
        let json = serde_json::to_string(&mapping).unwrap();
        let decoded: GestureMapping = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.gesture, Gesture::Point);
    }

    #[test]
    fn bounding_box_serializes() {
        let bb = BoundingBox {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.6,
        };
        let json = serde_json::to_string(&bb).unwrap();
        let decoded: BoundingBox = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.x, 0.1);
    }

    // ─── 线程安全 ─────────────────────────────────────────────────────────────

    #[test]
    fn gesture_input_is_thread_safe() {
        use std::thread;

        let input = GestureInput::new();
        let input_clone = input.clone();

        let h = thread::spawn(move || {
            input_clone.record_gesture(make_gesture_result(Gesture::Point, 0.9));
        });
        h.join().unwrap();

        assert_eq!(input.get_history(None).len(), 1);
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_gesture_to_intent() {
        let input = GestureInput::new();

        // 1. 校准
        input
            .calibrate(Gesture::ThumbsUp, vec![BoundingBox {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }])
            .unwrap();
        assert!(input.is_calibrated());

        // 2. 模拟识别结果
        let result = make_gesture_result(Gesture::ThumbsUp, 0.92);

        // 3. 记录历史
        input.record_gesture(result.clone());

        // 4. 转为意图
        let intent = input.gesture_to_intent(&result).unwrap();
        assert_eq!(intent.action, IntentAction::Approve);
        assert!(intent.confidence >= 0.7);

        // 5. 验证历史
        let history = input.get_history(None);
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn end_to_end_swipe_navigation() {
        let input = GestureInput::new();

        let result = make_gesture_result(Gesture::SwipeRight, 0.85);
        let intent = input.gesture_to_intent(&result).unwrap();
        assert_eq!(intent.action, IntentAction::Navigate);
    }

    #[test]
    fn end_to_end_pinch_zoom() {
        let input = GestureInput::new();

        let pinch = make_gesture_result(Gesture::Pinch, 0.88);
        let spread = make_gesture_result(Gesture::Spread, 0.90);

        let pinch_intent = input.gesture_to_intent(&pinch).unwrap();
        let spread_intent = input.gesture_to_intent(&spread).unwrap();

        assert_eq!(pinch_intent.action, IntentAction::Zoom);
        assert_eq!(spread_intent.action, IntentAction::Zoom);
    }
}
