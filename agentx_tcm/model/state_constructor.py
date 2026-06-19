import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import StateConstructorConfig


class RepositoryStateLayer(nn.Module):
    def __init__(self, repo_state_dim: int, state_dim: int, num_heads: int = 8, dropout: float = 0.1):
        super().__init__()
        self.repo_proj = nn.Linear(repo_state_dim, state_dim)
        self.repo_norm = nn.RMSNorm(state_dim)
        self.repo_attn = nn.MultiheadAttention(
            embed_dim=state_dim,
            num_heads=num_heads,
            dropout=dropout,
            batch_first=True,
        )
        self.repo_ffn = nn.Sequential(
            nn.Linear(state_dim, state_dim * 4),
            nn.SiLU(),
            nn.Linear(state_dim * 4, state_dim),
        )
        self.repo_ffn_norm = nn.RMSNorm(state_dim)

    def forward(self, state: torch.Tensor, repo_signal: Optional[torch.Tensor] = None) -> torch.Tensor:
        if repo_signal is None:
            return state
        repo_kv = self.repo_proj(repo_signal).unsqueeze(1)
        residual = state
        state_norm = self.repo_norm(state)
        attn_out, _ = self.repo_attn(
            state_norm.unsqueeze(1), repo_kv, repo_kv
        )
        state = residual + attn_out.squeeze(1)
        state = state + self.repo_ffn(self.repo_ffn_norm(state))
        return state


class TaskStateLayer(nn.Module):
    def __init__(self, task_state_dim: int, state_dim: int, num_heads: int = 8, dropout: float = 0.1):
        super().__init__()
        self.task_proj = nn.Linear(task_state_dim, state_dim)
        self.goal_cross_attn = nn.MultiheadAttention(
            embed_dim=state_dim,
            num_heads=num_heads,
            dropout=dropout,
            batch_first=True,
        )
        self.norm1 = nn.RMSNorm(state_dim)
        self.norm2 = nn.RMSNorm(state_dim)
        self.ffn = nn.Sequential(
            nn.Linear(state_dim, state_dim * 4),
            nn.SiLU(),
            nn.Linear(state_dim * 4, state_dim),
        )

    def forward(self, state: torch.Tensor, goal: Optional[torch.Tensor] = None) -> torch.Tensor:
        if goal is None:
            return state
        goal_kv = self.task_proj(goal).unsqueeze(1)
        residual = state
        state_norm = self.norm1(state)
        attn_out, _ = self.goal_cross_attn(
            state_norm.unsqueeze(1), goal_kv, goal_kv
        )
        state = residual + attn_out.squeeze(1)
        state = state + self.ffn(self.norm2(state))
        return state


class ConstraintTracker(nn.Module):
    def __init__(self, constraint_dim: int, state_dim: int, num_constraints: int = 32):
        super().__init__()
        self.constraint_slots = nn.Parameter(
            torch.randn(1, num_constraints, constraint_dim) * 0.02
        )
        self.constraint_proj = nn.Linear(constraint_dim, state_dim)
        self.slot_attn = nn.MultiheadAttention(
            embed_dim=state_dim, num_heads=4, batch_first=True
        )
        self.norm = nn.RMSNorm(state_dim)

    def forward(self, state: torch.Tensor, constraint_mask: Optional[torch.Tensor] = None) -> torch.Tensor:
        batch_size = state.shape[0]
        constraints = self.constraint_proj(self.constraint_slots.expand(batch_size, -1, -1))

        if constraint_mask is not None:
            constraints = constraints * constraint_mask.unsqueeze(-1)

        state_q = state.unsqueeze(1)
        attn_out, _ = self.slot_attn(state_q, constraints, constraints)
        state = state + self.norm(attn_out.squeeze(1))
        return state


class PresentStateConstructor(nn.Module):
    def __init__(self, config: StateConstructorConfig, event_dim: int = 512, hidden_size: int = 2048):
        super().__init__()
        self.config = config

        self.event_to_state = nn.Linear(event_dim, state_dim := config.state_dim)

        self.repo_state_layer = RepositoryStateLayer(
            repo_state_dim=config.repo_state_dim,
            state_dim=state_dim,
            num_heads=config.num_state_heads,
            dropout=config.dropout,
        )

        self.task_state_layer = TaskStateLayer(
            task_state_dim=config.task_state_dim,
            state_dim=state_dim,
            num_heads=config.num_state_heads,
            dropout=config.dropout,
        )

        self.constraint_tracker = ConstraintTracker(
            constraint_dim=config.constraint_dim,
            state_dim=state_dim,
        )

        self.confidence_head = nn.Sequential(
            nn.Linear(state_dim, config.confidence_dim),
            nn.SiLU(),
            nn.Linear(config.confidence_dim, 1),
            nn.Sigmoid(),
        )

        self.time_pressure_head = nn.Sequential(
            nn.Linear(state_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )

        self.risk_level_head = nn.Sequential(
            nn.Linear(state_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )

        self.state_layers = nn.ModuleList(
            [
                nn.ModuleDict(
                    {
                        "norm1": nn.RMSNorm(state_dim),
                        "attn": nn.MultiheadAttention(
                            embed_dim=state_dim,
                            num_heads=config.num_state_heads,
                            dropout=config.dropout,
                            batch_first=True,
                        ),
                        "norm2": nn.RMSNorm(state_dim),
                        "ffn": nn.Sequential(
                            nn.Linear(state_dim, state_dim * 4),
                            nn.SiLU(),
                            nn.Linear(state_dim * 4, state_dim),
                        ),
                    }
                )
                for _ in range(config.num_state_layers)
            ]
        )

        self.state_norm = nn.RMSNorm(state_dim)

    def forward(
        self,
        event_repr: torch.Tensor,
        prev_state: Optional[torch.Tensor] = None,
        goal: Optional[torch.Tensor] = None,
        constraint_mask: Optional[torch.Tensor] = None,
        repo_signal: Optional[torch.Tensor] = None,
    ) -> dict:
        state = self.event_to_state(event_repr)

        if prev_state is not None:
            state = state + prev_state

        state = self.repo_state_layer(state, repo_signal)

        state = self.task_state_layer(state, goal)

        state = self.constraint_tracker(state, constraint_mask)

        state_seq = state.unsqueeze(1)
        for layer in self.state_layers:
            residual = state_seq
            state_norm = layer["norm1"](state_seq)
            attn_out, _ = layer["attn"](state_norm, state_norm, state_norm)
            state_seq = residual + attn_out
            state_seq = state_seq + layer["ffn"](layer["norm2"](state_seq))

        state = self.state_norm(state_seq.squeeze(1))

        confidence = self.confidence_head(state)
        time_pressure = self.time_pressure_head(state)
        risk_level = self.risk_level_head(state)

        return {
            "state": state,
            "confidence": confidence,
            "time_pressure": time_pressure,
            "risk_level": risk_level,
        }
