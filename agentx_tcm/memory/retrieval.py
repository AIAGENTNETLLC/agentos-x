"""出口召回层 (T2c)

双层记忆出口：
  神经层  → memory_field 的 working_trace attention weights → 高权重 slot
  原始层  → slot→event_id 映射 → store.read_by_id → 原文（保真用户输入）

接口：
  MemoryRetriever.retrieve(query_text, ingestion, top_k) -> Dict
  MemoryRetriever.summarize(query_text, ingestion, max_items) -> str
  MemoryRetriever.value_memory_top_entries(top_k) -> List[Dict]

注意：
  - query 步骤用 write_trace=False 不污染 working_trace buffer
  - 未训练随机参数下 attention 权重可能均匀/噪声，召回相关性弱是预期（T3 训练后才准）
  - 本层验证管线闭环（写入→映射→召回→回查原文），非语义准确性
"""
from __future__ import annotations

import torch
from typing import Any, Dict, List, Optional, TYPE_CHECKING

from ..config import CodeEventType

if TYPE_CHECKING:
    from ..inference.runtime import TCMRuntime
    from .ingestion import MemoryIngestionPipeline
    from .store import MemoryStore


class MemoryRetriever:
    """出口召回器：神经向量 attention → slot → event_id → 原文。

    Args:
        runtime: TCMRuntime 实例（含 slot↔event_id 映射）
        store:   MemoryStore 实例（原始记忆 JSONL 事实源）
    """

    def __init__(self, runtime: "TCMRuntime", store: "MemoryStore") -> None:
        self._runtime = runtime
        self._store = store

    # ------------------------------------------------------------------ #
    # 公开接口
    # ------------------------------------------------------------------ #

    def retrieve(
        self,
        query_text: str,
        ingestion: "MemoryIngestionPipeline",
        top_k: int = 4,
    ) -> Dict[str, Any]:
        """用 query_text 查询 working_trace，回查原文。

        流程：
          ① query_text → ingestion.ingest_text（OBSERVATION·write_trace=False 不污染 store）
          ② runtime.step(write_trace=False) → attention_weights["working_trace"]
          ③ working_trace attention 取 top_k slot（按 mean attention weight 降序）
          ④ slot → slot_to_event_id → store.read_by_id → 原文

        Returns:
            {
              "activated_memory": Tensor,  # memory_field fused 输出
              "top_k": [
                {
                  "slot": int,
                  "weight": float,
                  "event_id": int | None,
                  "content": str | None,   # 原文（event_id 命中时）
                  "event_type": str | None,
                  "occurred_at": float | None,
                }
              ]
            }
        """
        # ① ingestion（query 用·不落盘到 store 或标记为纯 query）
        # 使用 OBSERVATION 类型；不落 store：直接构造 tensor 而不调 store.append
        tensors = ingestion._make_event_tensors(
            content=query_text,
            event_type=CodeEventType.OBSERVATION,
            occurred_at=ingestion._resolve_time(None),
            episode_start=ingestion._episode_start_time or ingestion._resolve_time(None),
            uncertainty=0.0,
            value_signal=0.0,
        )

        input_ids = tensors["input_ids"].unsqueeze(0)  # (1, seq)
        event_type_ids = tensors["event_type_ids"].unsqueeze(0)  # (1, seq)

        # ② step（write_trace=False 不写入 working_trace·不更新 slot 映射）
        with torch.no_grad():
            step_out = self._runtime.step(
                input_ids=input_ids,
                wall_clock=tensors["wall_clock"],
                relative_time=tensors["relative_time"],
                duration=tensors["duration"],
                periodicity=tensors["periodicity"],
                uncertainty=tensors["uncertainty"],
                value_signal=tensors["value_signal"],
                event_type_ids=event_type_ids,
                write_trace=False,
            )

        activated_memory = step_out["activated_memory"]
        attn_weights = step_out.get("attention_weights", {})

        # ③ 取 working_trace attention weights
        # wt_attn shape: (B, num_slots) — MemoryRetrievalHead 已 mean over heads + squeeze query dim
        wt_attn = attn_weights.get("working_trace")  # (1, num_slots) or None
        if wt_attn is None:
            # fallback: 全零权重
            num_slots = self._runtime._max_working_trace_slots
            wt_attn = torch.zeros(1, num_slots)

        # 取 batch=0 的 slot weights，转 cpu
        slot_weights = wt_attn[0].detach().cpu()  # (num_slots,)

        # top_k slot（只从已写入的槽位中取）
        filled = self._runtime._slots_filled
        if filled == 0:
            # 没有任何已写入 slot，返回空
            return {
                "activated_memory": activated_memory,
                "top_k": [],
            }

        # 仅考虑有效槽位 [0, filled) 或全部（满时）
        effective_slots = min(filled, slot_weights.shape[0])
        valid_weights = slot_weights[:effective_slots]  # (effective_slots,)

        # 实际 top_k 不超过有效槽数
        actual_k = min(top_k, effective_slots)
        top_values, top_indices = torch.topk(valid_weights, actual_k)

        # ④ slot → event_id → store.read_by_id
        results = []
        for rank, (slot_idx_t, weight_t) in enumerate(zip(top_indices, top_values)):
            slot_idx = slot_idx_t.item()
            weight = weight_t.item()
            event_id = self._runtime.get_slot_event_id(slot_idx)

            content = None
            event_type = None
            occurred_at = None

            if event_id is not None:
                record = self._store.read_by_id(event_id)
                if record is not None:
                    content = record.get("content")
                    event_type = record.get("event_type")
                    occurred_at = record.get("occurred_at")

            results.append({
                "slot": slot_idx,
                "weight": weight,
                "event_id": event_id,
                "content": content,
                "event_type": event_type,
                "occurred_at": occurred_at,
            })

        return {
            "activated_memory": activated_memory,
            "top_k": results,
        }

    def summarize(
        self,
        query_text: str,
        ingestion: "MemoryIngestionPipeline",
        max_items: int = 4,
    ) -> str:
        """召回后按权重拼接原文摘要（加权拼接·非神经生成·神经摘要头留 T3）。

        格式：
          [记忆 1 | weight=0.1234 | OBSERVATION | event_id=2]
          <原文内容>
          ---
          [记忆 2 | ...]
          ...

        只包含 content 非空的项。
        """
        result = self.retrieve(query_text, ingestion, top_k=max_items)
        top_k = result["top_k"]

        if not top_k:
            return "（无已写入记忆·working_trace 为空）"

        parts = []
        for i, item in enumerate(top_k):
            if item["content"] is None:
                continue
            header = (
                f"[记忆 {i+1} | weight={item['weight']:.4f} | "
                f"{item['event_type'] or 'UNKNOWN'} | "
                f"event_id={item['event_id']}]"
            )
            parts.append(f"{header}\n{item['content']}")

        if not parts:
            return "（召回槽位无对应原文·event_id 未映射或 store 无记录）"

        return "\n---\n".join(parts)

    def value_memory_top_entries(self, top_k: int = 8) -> List[Dict[str, Any]]:
        """value_memory Parameter 取高范数槽（可观测面·「用户说的最重要」）。

        value_memory 是 nn.Parameter shape (1, max_value_memories, memory_dim)。
        范数 = 每个槽向量的 L2 范数，反映该槽的激活强度。
        未训练时范数接近 N(0, 0.02) 初始化的期望值，分布接近均匀。

        Returns:
            [{slot, norm, vector_snippet}]  # vector_snippet 是前 4 维便于调试
        """
        vm = self._runtime.model.memory_field.value_memory  # (1, max_val, dim)
        vm_detach = vm.detach().squeeze(0).cpu()  # (max_val, dim)
        norms = vm_detach.norm(dim=-1)  # (max_val,)

        actual_k = min(top_k, norms.shape[0])
        top_vals, top_idxs = torch.topk(norms, actual_k)

        entries = []
        for slot_t, norm_t in zip(top_idxs, top_vals):
            slot = slot_t.item()
            norm = norm_t.item()
            snippet = vm_detach[slot, :4].tolist()
            entries.append({
                "slot": slot,
                "norm": norm,
                "vector_snippet_dim0_3": snippet,
            })
        return entries
