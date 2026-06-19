"""
T3c / P2-2 启发式 label 注入.

本模块提供:
  1. fill_test_outcome_heuristic — T3c-v1 test_outcome label 填充 (不依赖真实 sandbox)
  2. describe_retrieval_pair_heuristic — P2-2 记忆检索正负样本对构造规则文档
     (实际构造在 TCMLoss.MemoryRetrievalContrastiveLoss.forward 里 in-batch 完成,
      此函数只供注释 / 调试 / 未来 offline pair mining 使用)

真 sandbox label（T3c-真sandbox）需要：
  - 被测项目 + pytest 工具链
  - SandboxConfig(enabled=True) + sandbox.py Executor
  - 成本高，留后续 T4 阶段接入

启发式规则（T3c-v1）：
  - episode.outcome == "merged" 或 "pass" → test_outcome_label = 1.0（成功）
  - episode.outcome 含 "fail" / "error" / "reject" → 0.0（失败）
  - 否则回退到末 event 的 value_signal:
      value_signal > 0 → 1.0, 否则 0.0
"""
from __future__ import annotations

from typing import Dict, List, Tuple

from .data import CodeEvent, TrainingEpisode


_POSITIVE_OUTCOMES = {"merged", "pass", "passed", "success", "ok", "done", "accepted"}
_NEGATIVE_KEYWORDS = {"fail", "error", "reject", "rejected", "failed", "exception", "crash"}


def fill_test_outcome_heuristic(episodes: List[TrainingEpisode]) -> List[TrainingEpisode]:
    """原地填充 episode.labels.test_outcome_label（启发式，T3c-v1）。

    返回同一列表（原地修改，方便链式调用）。

    规则优先级:
    1. episode.outcome 精确匹配正集 → 1.0
    2. episode.outcome 含负关键字 → 0.0
    3. 末 event value_signal > 0 → 1.0，否则 0.0
    """
    for ep in episodes:
        outcome_lower = (ep.outcome or "").strip().lower()

        if outcome_lower in _POSITIVE_OUTCOMES:
            label = 1.0
        elif any(kw in outcome_lower for kw in _NEGATIVE_KEYWORDS):
            label = 0.0
        else:
            # 回退：按末事件 value_signal 判断
            if ep.events:
                last_ev = sorted(ep.events, key=lambda e: e.sequence_index)[-1]
                label = 1.0 if last_ev.value_signal > 0 else 0.0
            else:
                label = 0.0

        ep.labels.test_outcome_label = label

    return episodes


def describe_retrieval_pair_heuristic() -> str:
    """P2-2 记忆检索正负样本对构造规则（文档函数，供调试 / 未来 offline mining 参考）.

    在线构造规则（MemoryRetrievalContrastiveLoss.forward 实现）:
      正样本对 (i, j):
        - label_tokens[i, 0] == label_tokens[j, 0]
          即同一 batch 内两个样本的 next-event event_type token 相同
          → 它们预期应召回相似类型的历史记忆

      负样本对 (i, j):
        - label_tokens[i, 0] != label_tokens[j, 0]
          → 不同 event_type, 预期记忆向量应有区分

      设计理由:
        - event_type token 来自 namespace sha256 (ns:type:<type.value>),
          同 type 的 token 值相同且唯一, 天然作为正样本判定键
        - content/actor/meta 槽不同 → 同 type 但内容有差异 → 构成 hard negative 变体
        - batch-level InfoNCE 无需预计算 offline pairs, 每步自动充分利用 batch 多样性

    离线 pair mining (T4 阶段可接入):
      对跨 episode 的同 task / 同 content_ref event 作为强正样本,
      时间窗口 (abs(occurred_at_i - occurred_at_j) < threshold) 内的相邻 event 作为近邻正样本。
    """
    return describe_retrieval_pair_heuristic.__doc__ or ""


def build_retrieval_pairs_from_episode(
    episode: TrainingEpisode,
    window_seconds: float = 300.0,
) -> Tuple[List[Tuple[CodeEvent, CodeEvent]], List[Tuple[CodeEvent, CodeEvent]]]:
    """P2-2 离线 pair mining — 从单个 episode 内构造正负样本对 (T4 阶段 offline 用).

    正样本: 时间窗口内 (|t_i - t_j| < window_seconds) 且 event_type 相同的 (i, j)
    负样本: 时间窗口外或 event_type 不同的 (i, j)

    当前未在训练循环中调用 (在线 batch 构造已够用),
    保留供调试、数据分析和 T4 offline precomputed pair 接入。

    返回: (positive_pairs, negative_pairs)
    """
    events = sorted(episode.events, key=lambda e: e.sequence_index)
    positive_pairs: List[Tuple[CodeEvent, CodeEvent]] = []
    negative_pairs: List[Tuple[CodeEvent, CodeEvent]] = []

    for i, ev_i in enumerate(events):
        for j, ev_j in enumerate(events):
            if i >= j:
                continue
            same_type = ev_i.event_type == ev_j.event_type
            in_window = abs(ev_i.occurred_at - ev_j.occurred_at) < window_seconds
            if same_type and in_window:
                positive_pairs.append((ev_i, ev_j))
            else:
                negative_pairs.append((ev_i, ev_j))

    return positive_pairs, negative_pairs
