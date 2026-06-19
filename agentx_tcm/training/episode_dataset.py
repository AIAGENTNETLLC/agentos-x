"""
EpisodeSequenceDataset — P4-2 修: 接入领域 BPE tokenizer，替换 sha256 占位。

契约 (P4-2 新):
  - input_ids 形状 [max_seq, T_EVENT]（单样本），collate 后 [B, max_seq, T_EVENT]
    T_EVENT = 64（BPE 序列，截断/pad，pad_id=0）
    每个 event 文本按 train_bpe.py 同格式拼接（event_type|actor|target_ref|content）
    → BPE encode → token ids，保留完整语义子词。
  - 其余时序字段 [max_seq] / collate [B, max_seq] 不变。
  - labels 形状 [1]（单样本），collate 后 [B]，label 用 next-event BPE 首 token。
  - label_tokens [4] → collate [B, 4]，输出端 multi_slot_head 监督前 4 个 BPE token。
  - 自监督 = next-event 预测: input 用 events[:-1], label = events[-1] 的 BPE token 表示。

根因修复 (P4-2):
  sha256 % 1024 在真实 content 上碰撞率 100%（14994 唯一 content 全挤 1024 桶）
  → BPE-8192 碰撞率 0%，中英文均有语义子词，模型能真正区分 event 内容。
"""
from __future__ import annotations

import os
from typing import Dict, List, Optional

import torch
from torch.utils.data import Dataset

from .data import CodeEvent, TrainingEpisode, _EVENT_TYPE_TO_ID

# 每个 event 的 BPE token 序列长度（截断/pad，pad_id=0）
T_EVENT: int = 64

# output 端 multi_slot_head 监督的 token 数（前 4 个 BPE token）
_LABEL_SLOTS: int = 4

# BPE tokenizer 路径（相对于本文件所在 training/ 目录向上两级到 agentx_tcm 根）
_TOKENIZER_PATH: str = os.path.join(
    os.path.dirname(os.path.abspath(__file__)),
    "..", "tokenizer", "agentx_bpe.json",
)

# --------------------------------------------------------------------------
# 模块级 lazy singleton：避免每次 __getitem__ 都重新 load tokenizer
# --------------------------------------------------------------------------
_bpe_tokenizer = None  # type: Optional[object]  # tokenizers.Tokenizer


def _get_bpe_tokenizer():
    """Lazy-load BPE tokenizer（仅首次调用时加载一次）。"""
    global _bpe_tokenizer
    if _bpe_tokenizer is not None:
        return _bpe_tokenizer
    try:
        from tokenizers import Tokenizer  # type: ignore
    except ImportError as exc:
        raise ImportError(
            "[episode_dataset] `tokenizers` 库未安装。\n"
            "  宇上训练: source ~/tcm-env/bin/activate（已含 tokenizers）\n"
            "  本机安装: pip install tokenizers"
        ) from exc
    path = os.path.normpath(_TOKENIZER_PATH)
    if not os.path.exists(path):
        raise FileNotFoundError(
            f"[episode_dataset] BPE tokenizer 文件不存在: {path}\n"
            "  请先在宇上运行 P4-1: python agentx_tcm/scripts/train_bpe.py"
        )
    _bpe_tokenizer = Tokenizer.from_file(path)
    return _bpe_tokenizer


def _build_event_text(event: CodeEvent) -> str:
    """将 event 字段拼接为文本，与 train_bpe.py iter_event_texts 同格式。

    格式: 非空字段用 " | " 分隔
    字段顺序: event_type | actor | target_ref | content
    """
    parts: List[str] = []
    if event.event_type is not None:
        parts.append(event.event_type.value)
    actor_val = getattr(event, "actor", None)
    if actor_val:
        parts.append(str(actor_val))
    target_val = getattr(event, "target_ref", None)
    if target_val:
        parts.append(str(target_val))
    # content: 优先 content 字段，回退 content_ref
    content_val = getattr(event, "content", None) or getattr(event, "content_ref", None) or ""
    if content_val:
        parts.append(str(content_val))
    return " | ".join(parts) if parts else event.event_type.value


def _event_to_tokens(event: CodeEvent, vocab_size: int) -> List[int]:
    """把单个 event 用 BPE 编码为 T_EVENT=64 长度的 token 序列（截断/pad）。

    - 加载 agentx_bpe.json（模块级 singleton，只加载一次）
    - event 文本按 train_bpe.py 同格式拼接 → BPE encode → token ids
    - 截断到 T_EVENT=64；不足则右侧 pad 0
    - pad_id = 0（与 BPE 训练时 [PAD] token_id=0 一致）

    vocab_size 参数保留以兼容现有调用接口，BPE 编码时不再使用。
    """
    tok = _get_bpe_tokenizer()
    text = _build_event_text(event)
    enc = tok.encode(text)
    ids: List[int] = enc.ids[:T_EVENT]          # 截断
    # pad 到 T_EVENT
    if len(ids) < T_EVENT:
        ids = ids + [0] * (T_EVENT - len(ids))
    return ids


# 向后兼容别名：外部代码若只需要单 token 标签可用此函数
def _event_to_token(event: CodeEvent, vocab_size: int) -> int:
    """兼容接口：返回 BPE 序列的首 token。"""
    return _event_to_tokens(event, vocab_size)[0]


class EpisodeSequenceDataset(Dataset):
    """将 TrainingEpisode 列表转换为 TCMModel 可消费的序列样本.

    Args:
        episodes:   TrainingEpisode 列表，每个 episode 至少需要 2 个 event.
        max_seq:    每个样本的最大序列长度（对应 event_encoder.max_event_sequence）.
        vocab_size: token 词表大小（对应 TCMConfig.vocab_size，BPE 编码不再用此值但保留接口）.
        t_event:    每个 event 的 BPE token 序列长度，默认 T_EVENT=64（截断/pad）。
    """

    def __init__(
        self,
        episodes: List[TrainingEpisode],
        max_seq: int = 64,
        vocab_size: int = 1024,
        t_event: int = T_EVENT,
    ) -> None:
        self.max_seq = max_seq
        self.vocab_size = vocab_size
        self.t_event = t_event
        # 过滤掉 event 数 < 2 的 episode（无法做 next-event 自监督）
        self.episodes = [ep for ep in episodes if len(ep.events) >= 2]

    def __len__(self) -> int:
        return len(self.episodes)

    def __getitem__(self, idx: int) -> Dict[str, torch.Tensor]:
        ep = self.episodes[idx]
        # 按 sequence_index 排序，确保时序正确
        sorted_events: List[CodeEvent] = sorted(ep.events, key=lambda e: e.sequence_index)

        # 自监督分割: 输入 = 前 N-1 个 event, label = 最后一个 event 的 token 表示
        input_events = sorted_events[:-1]
        label_event = sorted_events[-1]

        # label: BPE 序列的前 _LABEL_SLOTS=4 个 token（供 P2-2 细粒度 multi_slot 监督）
        # 注意: input 端每个 event 用 T_EVENT=64 token 序列，output 端 multi_slot_head
        #       只监督前 4 个 BPE token，控制 head 大小，不受 input 长度影响。
        # P4-3 修: label 取 next-event 的 content 字段单独 BPE encode(真信息)。
        # 原 bug: 取整 event 文本(type|actor|content)前 4 token = event_type 前缀(高度可预测),
        #         multi_slot_acc 假性 1.0, content 真信息根本没被监督。
        # 改: 只 encode content 字段; content 空(~17%)则全 pad 0, MultiSlotLMLoss ignore_index=0 跳过。
        _content_val = (getattr(label_event, "content", None) or getattr(label_event, "content_ref", None)
                        or getattr(label_event, "target_ref", None) or getattr(label_event, "actor", None) or "")
        if _content_val:
            _cids = _get_bpe_tokenizer().encode(str(_content_val)).ids[:_LABEL_SLOTS]
            label_toks = _cids + [0] * (_LABEL_SLOTS - len(_cids))
        else:
            label_toks = [0] * _LABEL_SLOTS
        label_token = label_toks[0]  # content 首 token, 兼容单标量 [B] 标签

        # 截断到 max_seq
        input_events = input_events[: self.max_seq]
        n = len(input_events)  # 实际填入的长度

        # 初始化为 0（pad）
        # input_ids: [max_seq, t_event]，0 = pad token（各槽均为 0）
        input_ids    = torch.zeros(self.max_seq, self.t_event, dtype=torch.long)
        wall_clock   = torch.zeros(self.max_seq, dtype=torch.float32)
        relative_time = torch.zeros(self.max_seq, dtype=torch.float32)
        duration     = torch.zeros(self.max_seq, dtype=torch.float32)
        periodicity  = torch.zeros(self.max_seq, dtype=torch.float32)
        uncertainty  = torch.zeros(self.max_seq, dtype=torch.float32)
        value_signal = torch.zeros(self.max_seq, dtype=torch.float32)
        event_type_ids = torch.zeros(self.max_seq, dtype=torch.long)

        # 填入实际 event
        max_occurred = max(e.occurred_at for e in input_events) if n > 0 else 1.0
        max_occurred = max_occurred if max_occurred > 0 else 1.0

        for i, ev in enumerate(input_events):
            toks = _event_to_tokens(ev, self.vocab_size)  # List[int], len=t_event
            input_ids[i] = torch.tensor(toks, dtype=torch.long)
            wall_clock[i]    = float(ev.occurred_at) / max_occurred  # 归一化到 [0,1]
            relative_time[i] = float(ev.sequence_index)
            duration[i]      = 1.0
            periodicity[i]   = 0.0
            uncertainty[i]   = float(ev.uncertainty)
            value_signal[i]  = float(ev.value_signal)
            event_type_ids[i] = _EVENT_TYPE_TO_ID.get(ev.event_type, 0)

        label = torch.tensor(label_token, dtype=torch.long)  # scalar → collate stacks to [B]
        label_tokens = torch.tensor(label_toks, dtype=torch.long)  # [_LABEL_SLOTS=4]

        out: Dict[str, torch.Tensor] = {
            "input_ids":      input_ids,      # [max_seq, t_event]
            "wall_clock":     wall_clock,      # [max_seq]
            "relative_time":  relative_time,   # [max_seq]
            "duration":       duration,        # [max_seq]
            "periodicity":    periodicity,     # [max_seq]
            "uncertainty":    uncertainty,     # [max_seq]
            "value_signal":   value_signal,    # [max_seq]
            "event_type_ids": event_type_ids,  # [max_seq]
            "label":          label,           # [] scalar
            "label_tokens":   label_tokens,    # [T_EVENT]
        }

        # T3c: test_outcome_label — per-episode scalar 标签，形状 [] (标量 tensor)
        # 来源: episode.labels.test_outcome_label (由 fill_test_outcome_heuristic 等预填)
        # 真 sandbox label 留后续 (T3c-真sandbox): SandboxConfig(enabled=True) + pytest 工具链
        if ep.labels is not None:
            tol = ep.labels.test_outcome_label
            if tol is not None:
                out["test_outcome_label"] = torch.tensor(float(tol), dtype=torch.float32)

        return out


def collate_episode_batch(batch: List[Dict[str, torch.Tensor]]) -> Dict[str, torch.Tensor]:
    """将 EpisodeSequenceDataset 的样本列表 collate 为 batch.

    输出形状:
      input_ids:      [B, max_seq, T_EVENT=64]  ← P4-2 新，BPE token 序列（pad_id=0）
      wall_clock:     [B, max_seq]
      relative_time:  [B, max_seq]
      duration:       [B, max_seq]
      periodicity:    [B, max_seq]
      uncertainty:    [B, max_seq]
      value_signal:   [B, max_seq]
      event_type_ids: [B, max_seq]
      labels:         [B]                       ← next-event BPE 首 token
      label_tokens:   [B, 4]                    ← next-event 前 4 个 BPE token，output 端监督

    可直接:
        model(**{k: v for k, v in out.items() if k not in ('labels','label_tokens')},
               labels=out['labels'])

    test_outcome_label: 仅当 batch 内所有样本都携带此字段时才 stack 为 [B]；
    否则略去（与 data.py collate 语义一致：全非 None 才聚合）。
    """
    keys_seq = [
        "wall_clock", "relative_time", "duration",
        "periodicity", "uncertainty", "value_signal", "event_type_ids",
    ]
    result: Dict[str, torch.Tensor] = {}
    # input_ids: [B, max_seq, T_EVENT]
    result["input_ids"] = torch.stack([item["input_ids"] for item in batch], dim=0)
    for k in keys_seq:
        result[k] = torch.stack([item[k] for item in batch], dim=0)  # [B, max_seq]
    result["labels"] = torch.stack([item["label"] for item in batch], dim=0)  # [B]
    result["label_tokens"] = torch.stack([item["label_tokens"] for item in batch], dim=0)  # [B, T_EVENT]

    # T3c: 仅全部样本都有 test_outcome_label 时才 stack → [B]
    tol_list = [item.get("test_outcome_label") for item in batch]
    if all(t is not None for t in tol_list):
        result["test_outcome_label"] = torch.stack(tol_list, dim=0)  # [B]

    return result
