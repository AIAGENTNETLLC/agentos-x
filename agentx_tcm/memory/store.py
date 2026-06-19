"""原始记忆存储层 (T2a)

设计原则：
- JSONL append-only: 每行一条记录，只追加不修改，会话即日志
- 原文完整保真: content 字段存原始文本，中文 ensure_ascii=False
- 崩溃安全: 每条写入后立即 flush
- event_id 单调递增整数，从 0 开始
- read_by_id 提供原文回查能力（TCM Memory Field 向量不可逆，出口摘要保真依赖此接口）
"""
from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any, Dict, List, Optional


class MemoryStore:
    """JSONL append-only 原始记忆存储。

    记录字段：
      event_id      (int)   单调递增主键，从 0 开始
      event_type    (str)   CodeEventType.name，如 "OBSERVATION"
      occurred_at   (float) Unix 秒
      sequence_index(int)   episode 内序号
      actor         (str)   发起方标识
      target_ref    (str)   目标引用
      content       (str)   原始文本，完整保真（中文 ensure_ascii=False）
      uncertainty   (float) 不确定度 [0, 1]
      value_signal  (float) 价值信号

    只读 index 在内存中按需建立（延迟构建）。
    """

    def __init__(self, path: str) -> None:
        self._path = Path(path)
        self._path.parent.mkdir(parents=True, exist_ok=True)
        # 延迟构建的内存 index: event_id -> 文件字节偏移（用于快速 seek 回查）
        self._index: Optional[Dict[int, int]] = None
        # 下一个 event_id = 已有行数
        self._next_id: Optional[int] = None

    # ------------------------------------------------------------------ #
    # 内部：初始化计数器 & index
    # ------------------------------------------------------------------ #
    def _ensure_loaded(self) -> None:
        if self._next_id is not None:
            return
        count = 0
        if self._path.exists():
            with self._path.open("r", encoding="utf-8") as f:
                for _ in f:
                    count += 1
        self._next_id = count
        # index 先不建，等 read_by_id 时才建
        self._index = None

    def _build_index(self) -> None:
        """按需构建 event_id -> 行字节偏移 的内存 index。"""
        self._index = {}
        if not self._path.exists():
            return
        with self._path.open("rb") as f:
            while True:
                offset = f.tell()
                line = f.readline()
                if not line:
                    break
                try:
                    record = json.loads(line.decode("utf-8"))
                    eid = record.get("event_id")
                    if eid is not None:
                        self._index[eid] = offset
                except json.JSONDecodeError:
                    pass  # 跳过损坏行

    # ------------------------------------------------------------------ #
    # 公开接口
    # ------------------------------------------------------------------ #
    def append(
        self,
        event_type: str,
        occurred_at: float,
        sequence_index: int,
        actor: str,
        target_ref: str,
        content: str,
        uncertainty: float = 0.0,
        value_signal: float = 0.0,
    ) -> int:
        """追加一条记忆记录，返回分配的 event_id。"""
        self._ensure_loaded()
        event_id = self._next_id

        record: Dict[str, Any] = {
            "event_id": event_id,
            "event_type": event_type,
            "occurred_at": occurred_at,
            "sequence_index": sequence_index,
            "actor": actor,
            "target_ref": target_ref,
            "content": content,
            "uncertainty": uncertainty,
            "value_signal": value_signal,
        }

        # 写 JSONL，每条后立即 flush，ensure_ascii=False 保中文
        with self._path.open("a", encoding="utf-8") as f:
            f.write(json.dumps(record, ensure_ascii=False) + "\n")
            f.flush()
            os.fsync(f.fileno())

        self._next_id += 1
        # index 失效，下次 read_by_id 时重建
        self._index = None
        return event_id

    def read_by_id(self, event_id: int) -> Optional[Dict[str, Any]]:
        """按 event_id 回查原文记录（出口摘要保真的关键路径）。"""
        if self._index is None:
            self._build_index()
        offset = self._index.get(event_id)  # type: ignore[union-attr]
        if offset is None:
            return None
        with self._path.open("rb") as f:
            f.seek(offset)
            line = f.readline()
        try:
            return json.loads(line.decode("utf-8"))
        except json.JSONDecodeError:
            return None

    def read_all(self) -> List[Dict[str, Any]]:
        """读取全部记录列表（按写入顺序）。"""
        if not self._path.exists():
            return []
        records = []
        with self._path.open("r", encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if not line:
                    continue
                try:
                    records.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
        return records

    def iter_recent(self, n: int) -> List[Dict[str, Any]]:
        """返回最近 n 条记录（尾部）。"""
        all_records = self.read_all()
        return all_records[-n:] if n < len(all_records) else all_records

    @property
    def path(self) -> str:
        return str(self._path)
