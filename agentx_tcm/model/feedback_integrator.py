import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import FeedbackConfig, FeedbackSourceType, ErrorCategory


class TemporalCreditAssigner(nn.Module):
    def __init__(self, attribution_dim: int, error_dim: int, num_layers: int = 3):
        super().__init__()
        layers = []
        in_dim = attribution_dim + error_dim
        for i in range(num_layers):
            out_dim = attribution_dim if i == num_layers - 1 else attribution_dim * 2
            layers.extend([
                nn.Linear(in_dim, out_dim),
                nn.SiLU(),
            ])
            in_dim = out_dim
        self.credit_network = nn.Sequential(*layers)
        self.credit_norm = nn.RMSNorm(attribution_dim)

    def forward(
        self,
        error_repr: torch.Tensor,
        attribution_context: torch.Tensor,
        time_distance: torch.Tensor,
    ) -> torch.Tensor:
        time_weight = torch.exp(-0.1 * time_distance.unsqueeze(-1))
        combined = torch.cat([error_repr, attribution_context * time_weight], dim=-1)
        credit = self.credit_network(combined)
        credit = self.credit_norm(credit)
        return credit


class FeedbackIntegrator(nn.Module):
    def __init__(self, config: FeedbackConfig, state_dim: int = 1024, prediction_dim: int = 512):
        super().__init__()
        self.config = config

        self.source_type_embedding = nn.Embedding(config.num_feedback_sources, 64)

        self.observation_proj = nn.Linear(state_dim, config.feedback_dim)
        self.prediction_proj = nn.Linear(prediction_dim, config.feedback_dim)

        self.error_computer = nn.Sequential(
            nn.Linear(config.feedback_dim * 2 + 64, config.error_dim),
            nn.SiLU(),
            nn.Linear(config.error_dim, config.error_dim),
        )

        self.error_classifier = nn.Sequential(
            nn.Linear(config.error_dim, 64),
            nn.SiLU(),
            nn.Linear(64, config.num_error_categories),
        )

        self.credit_assigner = TemporalCreditAssigner(
            attribution_dim=config.attribution_dim,
            error_dim=config.error_dim,
            num_layers=config.num_credit_layers,
        )

        self.state_update_gate = nn.Linear(state_dim + config.error_dim + config.attribution_dim, state_dim)
        self.state_update_proj = nn.Linear(config.error_dim, state_dim)
        self.memory_update_signal = nn.Linear(config.error_dim + config.attribution_dim, config.feedback_dim)

        self.feedback_norm = nn.RMSNorm(config.feedback_dim)

        self.feedback_history = None

    def init_feedback_history(self, batch_size: int, device: torch.device) -> None:
        self.feedback_history = {
            "errors": torch.zeros(batch_size, self.config.max_feedback_history, self.config.error_dim, device=device),
            "credits": torch.zeros(batch_size, self.config.max_feedback_history, self.config.attribution_dim, device=device),
            "write_idx": torch.zeros(batch_size, dtype=torch.long, device=device),
        }

    def forward(
        self,
        observed_state: torch.Tensor,
        predicted_state: torch.Tensor,
        attribution_context: torch.Tensor,
        time_distance: torch.Tensor,
        prev_state: Optional[torch.Tensor] = None,
        feedback_source_ids: Optional[torch.Tensor] = None,
    ) -> dict:
        obs_h = self.observation_proj(observed_state)
        pred_h = self.prediction_proj(predicted_state)

        if feedback_source_ids is not None:
            source_h = self.source_type_embedding(feedback_source_ids)
        else:
            source_h = torch.zeros(obs_h.shape[0], 64, device=obs_h.device)

        error_repr = self.error_computer(torch.cat([obs_h, pred_h, source_h], dim=-1))

        error_type = self.error_classifier(error_repr)

        credit = self.credit_assigner(error_repr, attribution_context, time_distance)

        if prev_state is not None:
            update_input = torch.cat([prev_state, error_repr, credit], dim=-1)
            gate = torch.sigmoid(self.state_update_gate(update_input))
            state_update = gate * self.state_update_proj(error_repr)
        else:
            state_update = torch.zeros_like(observed_state)
            gate = None

        memory_signal = self.memory_update_signal(torch.cat([error_repr, credit], dim=-1))
        memory_signal = self.feedback_norm(memory_signal)

        if self.feedback_history is not None and self.training:
            batch_size = error_repr.shape[0]
            for b in range(batch_size):
                idx = self.feedback_history["write_idx"][b].item() % self.config.max_feedback_history
                self.feedback_history["errors"][b, idx] = error_repr[b].detach()
                self.feedback_history["credits"][b, idx] = credit[b].detach()
                self.feedback_history["write_idx"][b] += 1

        return {
            "error_repr": error_repr,
            "error_type": error_type,
            "credit": credit,
            "state_update": state_update,
            "memory_update_signal": memory_signal,
            "update_gate": gate,
        }
