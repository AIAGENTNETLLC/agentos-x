"""入口提取流水线 (T2a)

把原始记忆条目转换成 TCMRuntime.step() 能消费的 event tensor dict。

Tokenizer 占位方案（T2a）：
  content -> input_ids 用「utf-8 字节 % vocab_size」取模映射。
  mini vocab_size=1024，utf-8 字节值 0-255，取模后 0-255，天然 < 1024，不会越界。
  截断/padding 到 max_seq（取自 config.event_encoder.max_event_sequence，默认 64）。
  这是 T2a 显式占位方案；真 BPE/SentencePiece tokenizer 留 T4 candle 阶段替换。

设计约束：
  - occurred_at=None 时通过可注入 clock 函数获取（测试传固定值，线上用 time.time）
  - input_ids 全部保证 < vocab_size（取模保证）
  - 原文落盘在 store.append 一步完成，tensor 构造不影响落盘完整性
"""
from __future__ import annotations

import os
import time
from typing import Any, Callable, Dict, List, Optional, Tuple

import torch

from ..config import CodeEventType, TCMConfig
from .store import MemoryStore

# CodeEventType 枚举到整数 id 的映射（与 training/data.py 保持一致）
_EVENT_TYPE_TO_ID: Dict[str, int] = {et.name: i for i, et in enumerate(CodeEventType)}


def _default_clock() -> float:
    return time.time()


def _content_to_input_ids(content: str, vocab_size: int, max_seq: int) -> torch.Tensor:
    """将文本编码为 input_ids（T2a 占位：utf-8 字节 % vocab_size）。

    保证：所有 id < vocab_size，长度 = max_seq（截断或 padding 到 0）。
    utf-8 字节范围 0-255，vocab_size=1024，取模结果 0-255 < 1024，不会越界。
    """
    raw_bytes = content.encode("utf-8")
    ids = [b % vocab_size for b in raw_bytes]
    # 截断
    if len(ids) > max_seq:
        ids = ids[:max_seq]
    # padding（用 0，pad token）
    while len(ids) < max_seq:
        ids.append(0)
    return torch.tensor(ids, dtype=torch.long)


class MemoryIngestionPipeline:
    """原始记忆入口提取流水线。

    流程：
      ① store.append -> event_id（原文落盘，事实源）
      ② 构造 TCMRuntime.step 入参 tensor dict（神经层消费）
      两步解耦：落盘失败不产生 tensor；tensor 构造错误不影响已落盘记录。
    """

    def __init__(
        self,
        config: TCMConfig,
        store: MemoryStore,
        device: str = "cpu",
        clock: Optional[Callable[[], float]] = None,
    ) -> None:
        self._config = config
        self._store = store
        self._device = device
        self._clock = clock if clock is not None else _default_clock
        self._vocab_size = config.vocab_size
        self._max_seq = config.event_encoder.max_event_sequence
        # episode 开始时间（用于计算 relative_time）；可通过 reset_episode 重置
        self._episode_start_time: Optional[float] = None

    def reset_episode(self, episode_start: float) -> None:
        """重置 episode 起点时间，relative_time = occurred_at - episode_start。"""
        self._episode_start_time = episode_start

    def _resolve_time(self, occurred_at: Optional[float]) -> float:
        return occurred_at if occurred_at is not None else self._clock()

    def _make_event_tensors(
        self,
        content: str,
        event_type: CodeEventType,
        occurred_at: float,
        episode_start: float,
        uncertainty: float,
        value_signal: float,
    ) -> Dict[str, Any]:
        """构造 TCMRuntime.step 所需的 tensor dict。"""
        input_ids = _content_to_input_ids(content, self._vocab_size, self._max_seq)
        # event_type_ids: shape [max_seq]（与 input_ids 同长）
        # event_encoder 期望 (B, SEQ) 的 event_type_ids，每个 token 位置都标记同一事件类型
        type_id = _EVENT_TYPE_TO_ID.get(event_type.name, 0)
        event_type_ids = torch.full(
            (self._max_seq,), type_id, dtype=torch.long, device=self._device
        )
        input_ids = input_ids.to(self._device)

        return {
            "input_ids": input_ids,               # shape [max_seq]，传给 step 时会 unsqueeze(0)
            "wall_clock": occurred_at,
            "relative_time": max(0.0, occurred_at - episode_start),
            "duration": 1.0,
            "periodicity": 0.0,
            "uncertainty": uncertainty,
            "value_signal": value_signal,
            "event_type_ids": event_type_ids,     # shape [1]
        }

    # ------------------------------------------------------------------ #
    # 公开接口
    # ------------------------------------------------------------------ #
    def ingest_text(
        self,
        content: str,
        event_type: CodeEventType = CodeEventType.OBSERVATION,
        occurred_at: Optional[float] = None,
        actor: str = "",
        target_ref: str = "",
        uncertainty: float = 0.0,
        value_signal: float = 0.0,
        episode_start: Optional[float] = None,
        sequence_index: int = 0,
    ) -> Tuple[int, Dict[str, Any]]:
        """摄入一条文本记忆。

        Returns:
            (event_id, event_tensors)
            event_id: 原始记忆落盘后分配的单调递增整数
            event_tensors: TCMRuntime.step 所需 kwarg dict
        """
        ts = self._resolve_time(occurred_at)
        ep_start = episode_start if episode_start is not None else (
            self._episode_start_time if self._episode_start_time is not None else ts
        )

        # ① 原文落盘（事实源）
        event_id = self._store.append(
            event_type=event_type.name,
            occurred_at=ts,
            sequence_index=sequence_index,
            actor=actor,
            target_ref=target_ref,
            content=content,
            uncertainty=uncertainty,
            value_signal=value_signal,
        )

        # ② 构造 tensor dict
        tensors = self._make_event_tensors(
            content=content,
            event_type=event_type,
            occurred_at=ts,
            episode_start=ep_start,
            uncertainty=uncertainty,
            value_signal=value_signal,
        )
        return event_id, tensors

    def ingest_disk_entry(
        self,
        path: str,
        event_type: CodeEventType = CodeEventType.OBSERVATION,
        value_signal: float = 0.0,
        actor: str = "filesystem",
        episode_start: Optional[float] = None,
        sequence_index: int = 0,
    ) -> Tuple[int, Dict[str, Any]]:
        """从磁盘文件读取内容作为记忆条目，文件 mtime 作为 occurred_at。"""
        content = open(path, "r", encoding="utf-8", errors="replace").read()
        mtime = os.path.getmtime(path)
        return self.ingest_text(
            content=content,
            event_type=event_type,
            occurred_at=mtime,
            actor=actor,
            target_ref=path,
            value_signal=value_signal,
            episode_start=episode_start,
            sequence_index=sequence_index,
        )

    def batch_ingest(
        self,
        items: List[Dict[str, Any]],
    ) -> List[Tuple[int, Dict[str, Any]]]:
        """批量摄入。items 每项是 ingest_text 的 kwargs dict。"""
        results = []
        for item in items:
            event_id, tensors = self.ingest_text(**item)
            results.append((event_id, tensors))
        return results
