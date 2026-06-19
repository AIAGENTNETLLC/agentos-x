"""store_adapter.py — T3b: MemoryStore JSONL → List[TrainingEpisode]

episode 切分逻辑:
  按写入顺序遍历 records; 当 record["sequence_index"] <= 上一条的 sequence_index
  时(回退 or 相等 or 不增)视为新会话边界, 切出新 episode.
  每个 episode 分配唯一 training_episode_id = f"ep-{i}".

P2-3 扩展:
  load_episodes_from_jsonl() — 从 prep_p2_data.py 生成的 JSONL 文件直接加载
  TrainingEpisode 列表，可替代 train_t3d.py 中的 _make_synth_episodes()。
"""
from __future__ import annotations

import json
from typing import Any, Dict, List

from ..config import CodeEventType
from ..memory.store import MemoryStore
from .data import CodeEvent, TrainingEpisode


def store_records_to_episodes(
    records: List[Dict[str, Any]],
    repo_ref: str = "agent-memory",
    task_source: str = "runtime",
) -> List[TrainingEpisode]:
    """将 MemoryStore.read_all() 返回的 record 列表转换为 TrainingEpisode 列表.

    Args:
        records:     MemoryStore.read_all() 返回的 dict 列表.
        repo_ref:    填入 TrainingEpisode.repo_ref.
        task_source: 填入 TrainingEpisode.task_source.

    Returns:
        List[TrainingEpisode], 每个 episode 至少 1 条 CodeEvent.
    """
    if not records:
        return []

    episodes: List[TrainingEpisode] = []
    current_events: List[CodeEvent] = []
    prev_seq: int = -1
    ep_index: int = 0

    def _flush(events: List[CodeEvent], ep_i: int) -> TrainingEpisode:
        ep_id = f"ep-{ep_i}"
        # 修正每个 event 的 episode_id（在切分完成后确定）
        for ev in events:
            ev.episode_id = ep_id
        ep = TrainingEpisode(
            training_episode_id=ep_id,
            repo_ref=repo_ref,
            task_source=task_source,
            events=list(events),
        )
        ep.refresh()
        return ep

    for record in records:
        seq_idx: int = int(record["sequence_index"])

        # 切分条件: sequence_index 回退（新会话边界）
        if current_events and seq_idx <= prev_seq:
            episodes.append(_flush(current_events, ep_index))
            ep_index += 1
            current_events = []

        # record → CodeEvent
        ev = CodeEvent(
            code_event_id=f"ev-{record['event_id']}",
            episode_id=f"ep-{ep_index}",  # 暂时用, _flush 会修正
            event_type=CodeEventType[record["event_type"]],  # name → 枚举
            occurred_at=float(record["occurred_at"]),
            sequence_index=seq_idx,
            actor=str(record["actor"]),
            target_ref=str(record["target_ref"]),
            content_ref=str(record["content"]),  # 原文 → content_ref, __post_init__ 算 hash
            uncertainty=float(record.get("uncertainty", 0.0)),
            value_signal=float(record.get("value_signal", 0.0)),
        )
        current_events.append(ev)
        prev_seq = seq_idx

    # 最后一组
    if current_events:
        episodes.append(_flush(current_events, ep_index))

    return episodes


def store_to_episodes(store: MemoryStore, **kw) -> List[TrainingEpisode]:
    """便捷封装: store.read_all() → store_records_to_episodes."""
    return store_records_to_episodes(store.read_all(), **kw)


def load_episodes_from_jsonl(
    path: str,
    repo_ref: str = "real-agent-sessions",
    task_source: str = "codex_session",
) -> List[TrainingEpisode]:
    """从 prep_p2_data.py 生成的 JSONL 文件加载 TrainingEpisode 列表.

    该文件中每行是一条 MemoryStore 兼容的 record（同 MemoryStore.read_all() 格式）。
    episode 边界由 sequence_index 回退检测（与 store_records_to_episodes 相同逻辑）。

    用法（替代 train_t3d.py 中的 _make_synth_episodes）:
        episodes = load_episodes_from_jsonl("/tmp/tcm_p2_episodes.jsonl")
        # 直接传给 EpisodeSequenceDataset / fill_test_outcome_heuristic

    若文件不存在，返回空列表并打印警告，调用方可回退到合成数据。

    Args:
        path:        prep_p2_data.py 生成的 JSONL 路径。
        repo_ref:    填入 TrainingEpisode.repo_ref。
        task_source: 填入 TrainingEpisode.task_source。

    Returns:
        List[TrainingEpisode]，每个 episode 至少含 1 个 CodeEvent。
    """
    import os
    if not os.path.exists(path):
        print(f"[store_adapter] WARNING: {path} 不存在，返回空列表。"
              f" 请先运行 scripts/prep_p2_data.py 生成真实 episode 数据。")
        return []

    records: List[Dict[str, Any]] = []
    with open(path, "r", encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                records.append(json.loads(line))
            except json.JSONDecodeError:
                pass

    if not records:
        print(f"[store_adapter] WARNING: {path} 为空或全部行解析失败。")
        return []

    return store_records_to_episodes(records, repo_ref=repo_ref, task_source=task_source)
