import math
import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import MemoryFieldConfig, MemoryType


class MemoryEntry(nn.Module):
    def __init__(self, memory_dim: int):
        super().__init__()
        self.memory_dim = memory_dim
        self.content_proj = nn.Linear(memory_dim, memory_dim)
        self.temporal_decay = nn.Parameter(torch.tensor(0.01))
        self.confidence_proj = nn.Linear(memory_dim, 1)
        self.value_weight_proj = nn.Linear(memory_dim, 1)

    def forward(
        self,
        content: torch.Tensor,
        age: torch.Tensor,
        last_used_age: torch.Tensor,
    ) -> torch.Tensor:
        decay = torch.exp(-F.softplus(self.temporal_decay) * age.unsqueeze(-1))
        recency = torch.exp(-0.1 * last_used_age.unsqueeze(-1))
        content_proj = self.content_proj(content)
        return content_proj * decay * recency


class MemoryRetrievalHead(nn.Module):
    def __init__(self, state_dim: int, memory_dim: int, head_dim: int = 64, num_heads: int = 8):
        super().__init__()
        self.num_heads = num_heads
        self.head_dim = head_dim
        self.scale = head_dim ** -0.5

        self.q_proj = nn.Linear(state_dim, num_heads * head_dim)
        self.k_proj = nn.Linear(memory_dim, num_heads * head_dim)
        self.v_proj = nn.Linear(memory_dim, num_heads * head_dim)
        self.out_proj = nn.Linear(num_heads * head_dim, state_dim)

    def forward(
        self,
        query: torch.Tensor,
        memory_keys: torch.Tensor,
        memory_values: torch.Tensor,
        memory_mask: Optional[torch.Tensor] = None,
    ) -> tuple:
        batch_size = query.shape[0]

        q = self.q_proj(query).view(batch_size, self.num_heads, self.head_dim)
        k = self.k_proj(memory_keys).view(batch_size, -1, self.num_heads, self.head_dim).transpose(1, 2)
        v = self.v_proj(memory_values).view(batch_size, -1, self.num_heads, self.head_dim).transpose(1, 2)

        q = q.unsqueeze(2)
        attn_weights = torch.matmul(q, k.transpose(-2, -1)) * self.scale

        if memory_mask is not None:
            attn_weights = attn_weights.masked_fill(
                memory_mask.unsqueeze(1).unsqueeze(2) == 0, float("-inf")
            )

        attn_weights = F.softmax(attn_weights, dim=-1)
        attn_weights = attn_weights.nan_to_num(0.0)
        attn_output = torch.matmul(attn_weights, v)
        attn_output = attn_output.transpose(1, 2).contiguous().view(batch_size, self.num_heads * self.head_dim)
        output = self.out_proj(attn_output)

        return output, attn_weights.mean(dim=1).squeeze(1)


class TemporalMemoryField(nn.Module):
    def __init__(self, config: MemoryFieldConfig, state_dim: int = 1024, hidden_size: int = 2048):
        super().__init__()
        self.config = config
        self.memory_dim = config.memory_dim
        self.num_memory_types = config.num_memory_types

        self.type_embeddings = nn.Embedding(config.num_memory_types, config.memory_dim)

        self.memory_write = nn.Linear(state_dim, config.memory_dim)
        self.memory_update_gate = nn.Linear(state_dim + config.memory_dim, config.memory_dim)

        self.retrieval_heads = nn.ModuleList(
            [
                MemoryRetrievalHead(
                    state_dim=state_dim,
                    memory_dim=config.memory_dim,
                    head_dim=config.memory_head_dim,
                    num_heads=config.num_memory_heads,
                )
                for _ in range(config.num_memory_types)
            ]
        )

        self.decay_rate_proj = nn.Linear(config.memory_dim, 1)
        self.confidence_proj = nn.Linear(config.memory_dim, 1)
        self.value_weight_proj = nn.Linear(config.memory_dim, 1)

        self.memory_fusion = nn.Sequential(
            nn.Linear(state_dim * config.num_memory_types, state_dim),
            nn.SiLU(),
            nn.Linear(state_dim, config.memory_dim),
        )

        self.register_buffer(
            "working_trace_buffer",
            torch.zeros(1, config.max_working_traces, config.memory_dim),
        )
        self.register_buffer(
            "working_trace_age",
            torch.zeros(1, config.max_working_traces),
        )
        self.register_buffer(
            "working_trace_mask",
            torch.zeros(1, config.max_working_traces, dtype=torch.bool),
        )

        self.episodic_memory = nn.Parameter(
            torch.randn(1, config.max_episodic_memories, config.memory_dim) * 0.02
        )
        self.semantic_memory = nn.Parameter(
            torch.randn(1, config.max_semantic_memories, config.memory_dim) * 0.02
        )
        self.procedural_memory = nn.Parameter(
            torch.randn(1, config.max_procedural_memories, config.memory_dim) * 0.02
        )
        self.value_memory = nn.Parameter(
            torch.randn(1, config.max_value_memories, config.memory_dim) * 0.02
        )
        self.counterexample_memory = nn.Parameter(
            torch.randn(1, config.max_counterexample_memories, config.memory_dim) * 0.02
        )

        self.memory_norm = nn.RMSNorm(config.memory_dim)

    def _retrieve_from_type(
        self,
        state: torch.Tensor,
        memory_bank: torch.Tensor,
        type_idx: int,
        memory_mask: Optional[torch.Tensor] = None,
    ) -> tuple:
        batch_size = state.shape[0]
        mem = memory_bank.expand(batch_size, -1, -1)
        type_embed = self.type_embeddings(
            torch.tensor(type_idx, device=state.device).expand(batch_size)
        ).unsqueeze(1)
        mem_typed = mem + type_embed

        output, attn_weights = self.retrieval_heads[type_idx](
            state, mem_typed, mem_typed, memory_mask
        )
        return output, attn_weights

    def _apply_temporal_decay(
        self,
        memory: torch.Tensor,
        age: torch.Tensor,
        confidence: torch.Tensor,
    ) -> torch.Tensor:
        decay_rate = F.softplus(self.decay_rate_proj(memory)).squeeze(-1)
        decay_factor = torch.exp(-decay_rate * age)
        confidence_score = torch.sigmoid(confidence.squeeze(-1))
        return memory * (decay_factor * confidence_score).unsqueeze(-1)

    def write_working_trace(self, event_repr: torch.Tensor, state: torch.Tensor) -> None:
        new_entry = self.memory_write(state)
        batch_size = new_entry.shape[0]

        if self.working_trace_mask.shape[0] < batch_size:
            self.working_trace_buffer = self.working_trace_buffer.expand(batch_size, -1, -1)
            self.working_trace_age = self.working_trace_age.expand(batch_size, -1)
            self.working_trace_mask = self.working_trace_mask.expand(batch_size, -1)

        # 每个 batch 行的已填槽数 = 该行 mask 中 True 的个数，即下一个写入位置
        write_idx = self.working_trace_mask.sum(dim=-1).long().clamp(
            0, self.config.max_working_traces - 1
        )

        for b in range(batch_size):
            idx = write_idx[b].item()
            self.working_trace_buffer[b, idx] = new_entry[b]
            self.working_trace_age[b, idx] = 0.0
            self.working_trace_mask[b, idx] = True

        self.working_trace_age[self.working_trace_mask] += 1.0

    def forward(
        self,
        state: torch.Tensor,
        temporal_context: Optional[torch.Tensor] = None,
    ) -> dict:
        batch_size = state.shape[0]

        memory_outputs = []

        wt_output, wt_attn = self._retrieve_from_type(
            state, self.working_trace_buffer.expand(batch_size, -1, -1), 0,
            self.working_trace_mask.expand(batch_size, -1),
        )
        memory_outputs.append(wt_output)

        ep_output, ep_attn = self._retrieve_from_type(state, self.episodic_memory, 1)
        memory_outputs.append(ep_output)

        sem_output, sem_attn = self._retrieve_from_type(state, self.semantic_memory, 2)
        memory_outputs.append(sem_output)

        proc_output, proc_attn = self._retrieve_from_type(state, self.procedural_memory, 3)
        memory_outputs.append(proc_output)

        val_output, val_attn = self._retrieve_from_type(state, self.value_memory, 4)
        memory_outputs.append(val_output)

        cex_output, cex_attn = self._retrieve_from_type(state, self.counterexample_memory, 5)
        memory_outputs.append(cex_output)

        fused = self.memory_fusion(torch.cat(memory_outputs, dim=-1))
        fused = self.memory_norm(fused)

        return {
            "activated_memory": fused,
            "attention_weights": {
                "working_trace": wt_attn,
                "episodic": ep_attn,
                "semantic": sem_attn,
                "procedural": proc_attn,
                "value": val_attn,
                "counterexample": cex_attn,
            },
        }
