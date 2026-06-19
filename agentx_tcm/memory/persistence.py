"""Memory Field 神经状态持久化 (T2b)

落盘格式：
  <path>/memory_field.pt   — torch.save(state_dict)，含：
      5 类 nn.Parameter (episodic/semantic/procedural/value/counterexample)
      3 个 buffer (working_trace_buffer / working_trace_age / working_trace_mask)
  <path>/memory_field_meta.json — 元信息（step_count / save_at / config 摘要）

"存储即记忆"：memory_field.pt 是 agent 的神经记忆文件。
  启动时 load，关闭时 save，跨会话连续积累。

路径约定：默认 ~/.agentx/memory/<agent_id>/，但构造时接受任意 path（便于测试）。

T4 迁移提示：当前用 torch.save(.pt)；T4 candle 阶段可改为 safetensors 格式，
  接口签名不变，只换底层序列化。
"""
from __future__ import annotations

import json
import os
from datetime import datetime, timezone
from typing import Any, Dict, Optional

import torch


class MemoryFieldPersistence:
    """TemporalMemoryField 神经状态落盘/加载工具（纯 static 方法）。"""

    # ------------------------------------------------------------------ #
    # 文件名常量
    # ------------------------------------------------------------------ #
    _WEIGHTS_FILE = "memory_field.pt"
    _META_FILE = "memory_field_meta.json"

    # ------------------------------------------------------------------ #
    # 默认路径工具
    # ------------------------------------------------------------------ #
    @staticmethod
    def default_path(agent_id: str) -> str:
        """返回 ~/.agentx/memory/<agent_id>/ 路径（不创建目录）。"""
        return os.path.join(os.path.expanduser("~"), ".agentx", "memory", agent_id)

    # ------------------------------------------------------------------ #
    # save
    # ------------------------------------------------------------------ #
    @staticmethod
    def save(model: Any, path: str, step_count: int = 0, extra_meta: Optional[Dict] = None) -> None:
        """将 model.memory_field 的神经状态持久化到 <path>/。

        落盘两个文件：
          memory_field.pt   — state_dict（含 5 类 Parameter + 3 个 buffer）
          memory_field_meta.json — 元信息

        Args:
            model:       TCMModel 实例（含 .memory_field 属性）
            path:        目标目录（自动创建）
            step_count:  当前 TCMRuntime.step_count，写入元信息
            extra_meta:  可选附加字段（会浅合并到元信息）
        """
        os.makedirs(path, exist_ok=True)

        memory_field = model.memory_field

        # ① state_dict（Parameter + buffer 全部包含）
        state = memory_field.state_dict()
        weights_path = os.path.join(path, MemoryFieldPersistence._WEIGHTS_FILE)
        torch.save(state, weights_path)

        # ② 元信息
        cfg = memory_field.config
        meta: Dict[str, Any] = {
            "step_count": step_count,
            "save_at": datetime.now(timezone.utc).isoformat(),
            "config_summary": {
                "memory_dim": cfg.memory_dim,
                "num_memory_types": cfg.num_memory_types,
                "max_working_traces": cfg.max_working_traces,
                "max_episodic_memories": cfg.max_episodic_memories,
                "max_semantic_memories": cfg.max_semantic_memories,
                "max_procedural_memories": cfg.max_procedural_memories,
                "max_value_memories": cfg.max_value_memories,
                "max_counterexample_memories": cfg.max_counterexample_memories,
            },
            "tensors": {k: list(v.shape) for k, v in state.items()},
        }
        if extra_meta:
            meta.update(extra_meta)

        meta_path = os.path.join(path, MemoryFieldPersistence._META_FILE)
        with open(meta_path, "w", encoding="utf-8") as f:
            json.dump(meta, f, ensure_ascii=False, indent=2)

    # ------------------------------------------------------------------ #
    # load
    # ------------------------------------------------------------------ #
    @staticmethod
    def load(model: Any, path: str, map_location: str = "cpu") -> Dict[str, Any]:
        """从 <path>/ 加载神经状态到 model.memory_field。

        Args:
            model:        TCMModel 实例
            path:         存档目录
            map_location: torch.load map_location（默认 "cpu"）

        Returns:
            加载的元信息 dict（来自 memory_field_meta.json）
        """
        weights_path = os.path.join(path, MemoryFieldPersistence._WEIGHTS_FILE)
        if not os.path.exists(weights_path):
            raise FileNotFoundError(f"memory_field.pt 不存在: {weights_path}")

        state = torch.load(weights_path, map_location=map_location, weights_only=True)
        model.memory_field.load_state_dict(state, strict=True)

        meta_path = os.path.join(path, MemoryFieldPersistence._META_FILE)
        meta: Dict[str, Any] = {}
        if os.path.exists(meta_path):
            with open(meta_path, "r", encoding="utf-8") as f:
                meta = json.load(f)

        return meta
