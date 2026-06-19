import math
import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import EventEncoderConfig, CodeEventType


class MultiScaleTemporalEncoding(nn.Module):
    def __init__(self, time_dim: int, max_period: float = 1e6):
        super().__init__()
        self.time_dim = time_dim
        self.max_period = max_period
        half_dim = time_dim // 2
        freqs = torch.exp(
            -math.log(max_period) * torch.arange(half_dim, dtype=torch.float32) / half_dim
        )
        self.register_buffer("freqs", freqs)

        self.duration_proj = nn.Linear(time_dim, time_dim)
        self.relative_proj = nn.Linear(time_dim, time_dim)
        self.periodicity_proj = nn.Linear(time_dim, time_dim)
        self.merge = nn.Linear(time_dim * 4, time_dim)

    def forward(
        self,
        wall_clock: torch.Tensor,
        relative_time: torch.Tensor,
        duration: torch.Tensor,
        periodicity: torch.Tensor,
    ) -> torch.Tensor:
        def _encode(t: torch.Tensor) -> torch.Tensor:
            args = t.unsqueeze(-1).float() * self.freqs.unsqueeze(0)
            return torch.cat([torch.cos(args), torch.sin(args)], dim=-1)

        t_wall = _encode(wall_clock)
        t_rel = self.relative_proj(_encode(relative_time))
        t_dur = self.duration_proj(_encode(duration))
        t_per = self.periodicity_proj(_encode(periodicity))

        return self.merge(torch.cat([t_wall, t_rel, t_dur, t_per], dim=-1))


class CodeEventTypeEncoder(nn.Module):
    def __init__(self, num_event_types: int, type_dim: int = 64):
        super().__init__()
        self.type_embedding = nn.Embedding(num_event_types, type_dim)
        self.type_proj = nn.Sequential(
            nn.Linear(type_dim, type_dim),
            nn.SiLU(),
            nn.Linear(type_dim, type_dim),
        )

    def forward(self, event_type_ids: torch.Tensor) -> torch.Tensor:
        embed = self.type_embedding(event_type_ids)
        return self.type_proj(embed)


class TemporalEventEncoder(nn.Module):
    """P2-1 修: 支持多 token 子序列 event 表示。

    input_ids 新契约: [B, S, T_event]
      - S = event 序列长度（每步 = 一个 event）
      - T_event = 每个 event 的子 token 数（默认 4 槽: type/actor/content/meta）
      - 兼容旧接口 [B, S]：当 input_ids.dim() == 2 时自动 unsqueeze(-1) 当作 T_event=1 处理

    intra-event pooling: embed 每槽 → mean pool over T_event dim → [B, S, hidden_size]
    之后流程与原来完全相同，输出 event_repr [B, S, event_dim] 不变。
    """

    def __init__(self, config: EventEncoderConfig, vocab_size: int = 128000, hidden_size: int = 2048):
        super().__init__()
        self.config = config

        self.token_embedding = nn.Embedding(vocab_size, hidden_size)

        self.event_type_encoder = CodeEventTypeEncoder(
            num_event_types=config.num_event_types,
            type_dim=config.action_dim,
        )

        self.actor_encoder = nn.Sequential(
            nn.Linear(hidden_size, config.actor_dim),
            nn.SiLU(),
            nn.Linear(config.actor_dim, config.actor_dim),
        )
        self.target_encoder = nn.Sequential(
            nn.Linear(hidden_size, config.object_dim),
            nn.SiLU(),
            nn.Linear(config.object_dim, config.object_dim),
        )
        self.content_encoder = nn.Sequential(
            nn.Linear(hidden_size, config.context_dim),
            nn.SiLU(),
            nn.Linear(config.context_dim, config.context_dim),
        )

        self.temporal_encoding = MultiScaleTemporalEncoding(config.time_dim)

        self.uncertainty_encoder = nn.Sequential(
            nn.Linear(1, config.uncertainty_dim),
            nn.SiLU(),
            nn.Linear(config.uncertainty_dim, config.uncertainty_dim),
        )
        self.value_signal_encoder = nn.Sequential(
            nn.Linear(1, config.value_signal_dim),
            nn.SiLU(),
            nn.Linear(config.value_signal_dim, config.value_signal_dim),
        )

        total_dim = (
            config.action_dim
            + config.actor_dim
            + config.object_dim
            + config.context_dim
            + config.time_dim
            + config.uncertainty_dim
            + config.value_signal_dim
        )
        self.event_fusion = nn.Sequential(
            nn.Linear(total_dim, config.event_dim),
            nn.SiLU(),
            nn.Linear(config.event_dim, config.event_dim),
        )

        self.event_norm = nn.RMSNorm(config.event_dim)

    def forward(
        self,
        input_ids: torch.Tensor,
        wall_clock: torch.Tensor,
        relative_time: torch.Tensor,
        duration: torch.Tensor,
        periodicity: torch.Tensor,
        uncertainty: torch.Tensor,
        value_signal: torch.Tensor,
        event_type_ids: Optional[torch.Tensor] = None,
    ) -> torch.Tensor:
        # --- intra-event multi-token pooling (P4-2: masked mean) ---
        # input_ids: [B, S, T_event] 或兼容旧 [B, S]（T_event=1）
        if input_ids.dim() == 2:
            # 兼容旧接口：[B, S] → [B, S, 1]
            input_ids = input_ids.unsqueeze(-1)
        # input_ids: [B, S, T_event]
        B, S, T = input_ids.shape
        # 展平 → embed
        flat_ids = input_ids.reshape(B * S * T)              # [B*S*T]
        flat_embeds = self.token_embedding(flat_ids)          # [B*S*T, hidden_size]
        token_embeds_3d = flat_embeds.reshape(B, S, T, -1)   # [B, S, T, hidden_size]

        # P4-2: masked mean — 只对有效 token (input_ids != 0) 求均值
        # pad_id=0, BPE 训练时 [PAD]=0；避免 pad token 稀释 event 表示
        # valid_mask: [B, S, T, 1]（float），0 = pad，1 = 有效
        valid_mask = (input_ids != 0).float().unsqueeze(-1)   # [B, S, T, 1]
        # 对每个 (b, s) 位置，若全 pad（理论不出现）则用均值代替；否则只聚合有效 token
        sum_embeds = (token_embeds_3d * valid_mask).sum(dim=2)  # [B, S, hidden_size]
        valid_count = valid_mask.sum(dim=2).clamp(min=1.0)      # [B, S, 1] — 防除零
        token_embeds = sum_embeds / valid_count                  # [B, S, hidden_size]
        # token_embeds: (B, S, hidden_size) — 每个 event step 的 masked mean pooled 表示

        if event_type_ids is not None:
            type_h = self.event_type_encoder(event_type_ids)   # (B, S, action_dim)
        else:
            type_h = torch.zeros(
                B, S, self.config.action_dim,
                device=token_embeds.device, dtype=token_embeds.dtype,
            )

        actor_h = self.actor_encoder(token_embeds)    # (B, S, actor_dim)
        target_h = self.target_encoder(token_embeds)  # (B, S, object_dim)
        content_h = self.content_encoder(token_embeds)  # (B, S, context_dim)

        temporal_h = self.temporal_encoding(wall_clock, relative_time, duration, periodicity)

        uncertainty_h = self.uncertainty_encoder(uncertainty.unsqueeze(-1))
        value_h = self.value_signal_encoder(value_signal.unsqueeze(-1))

        fused = torch.cat([type_h, actor_h, target_h, content_h, temporal_h, uncertainty_h, value_h], dim=-1)
        event_repr = self.event_fusion(fused)
        event_repr = self.event_norm(event_repr)

        return event_repr
