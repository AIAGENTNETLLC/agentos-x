import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import ActionSelectorConfig, ActionType


_ACTION_LIST = list(ActionType)


class ActionSelector(nn.Module):
    def __init__(self, config: ActionSelectorConfig, state_dim: int = 1024, prediction_dim: int = 512):
        super().__init__()
        self.config = config
        self.num_actions = len(_ACTION_LIST)

        self.state_action_proj = nn.Linear(state_dim, config.action_dim)
        self.prediction_action_proj = nn.Linear(prediction_dim, config.action_dim)
        self.goal_proj = nn.Linear(config.goal_dim, config.action_dim)
        self.risk_proj = nn.Linear(1, config.risk_dim)
        self.time_cost_proj = nn.Linear(1, config.time_cost_dim)

        total_dim = config.action_dim * 2 + config.action_dim + config.risk_dim + config.time_cost_dim

        self.action_scorer = nn.Sequential(
            nn.Linear(total_dim, config.action_dim * 2),
            nn.SiLU(),
            nn.Linear(config.action_dim * 2, config.action_dim),
            nn.SiLU(),
            nn.Linear(config.action_dim, self.num_actions),
        )

        self.action_value_head = nn.Sequential(
            nn.Linear(total_dim, config.action_dim),
            nn.SiLU(),
            nn.Linear(config.action_dim, 1),
        )

        self.action_norm = nn.RMSNorm(config.action_dim)

    def forward(
        self,
        state: torch.Tensor,
        prediction_repr: torch.Tensor,
        goal: Optional[torch.Tensor] = None,
        risk_level: Optional[torch.Tensor] = None,
        time_pressure: Optional[torch.Tensor] = None,
    ) -> dict:
        state_h = self.state_action_proj(state)
        pred_h = self.prediction_action_proj(prediction_repr)

        goal_h = self.goal_proj(goal) if goal is not None else torch.zeros(
            state.shape[0], self.config.action_dim, device=state.device
        )
        risk_h = self.risk_proj(risk_level) if risk_level is not None else torch.zeros(
            state.shape[0], self.config.risk_dim, device=state.device
        )
        time_h = self.time_cost_proj(time_pressure) if time_pressure is not None else torch.zeros(
            state.shape[0], self.config.time_cost_dim, device=state.device
        )

        combined = torch.cat([state_h, pred_h, goal_h, risk_h, time_h], dim=-1)

        action_logits = self.action_scorer(combined)

        if self.training:
            noise = torch.randn_like(action_logits) * self.config.exploration_rate
            action_logits = action_logits + noise

        action_probs = F.softmax(action_logits, dim=-1)
        action_values = self.action_value_head(combined)

        if self.training:
            action_dist = torch.distributions.Categorical(action_probs)
            selected_action = action_dist.sample()
            log_prob = action_dist.log_prob(selected_action)
        else:
            selected_action = action_probs.argmax(dim=-1)
            log_prob = None

        action_type_ids = selected_action % len(_ACTION_LIST)

        return {
            "action_logits": action_logits,
            "action_probs": action_probs,
            "action_values": action_values,
            "selected_action": selected_action,
            "action_type_ids": action_type_ids,
            "log_prob": log_prob,
        }
