import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import PredictionConfig, PredictionStatus, PredictionType, PredictionHorizon


class PredictionHead(nn.Module):
    def __init__(self, input_dim: int, prediction_dim: int, horizon: int):
        super().__init__()
        self.horizon = horizon
        self.prediction_proj = nn.Sequential(
            nn.Linear(input_dim, prediction_dim),
            nn.SiLU(),
            nn.Linear(prediction_dim, prediction_dim),
        )
        self.confidence_head = nn.Sequential(
            nn.Linear(prediction_dim, prediction_dim // 4),
            nn.SiLU(),
            nn.Linear(prediction_dim // 4, 1),
            nn.Sigmoid(),
        )
        self.falsifier_head = nn.Sequential(
            nn.Linear(prediction_dim, prediction_dim // 4),
            nn.SiLU(),
            nn.Linear(prediction_dim // 4, 1),
            nn.Sigmoid(),
        )

    def forward(self, x: torch.Tensor) -> dict:
        prediction = self.prediction_proj(x)
        confidence = self.confidence_head(prediction)
        falsifier_prob = self.falsifier_head(prediction)
        return {
            "prediction": prediction,
            "confidence": confidence,
            "falsifier_prob": falsifier_prob,
        }


class CodingPredictionHead(nn.Module):
    def __init__(self, input_dim: int, prediction_dim: int, num_types: int = 6):
        super().__init__()
        self.type_proj = nn.Linear(input_dim, prediction_dim * num_types)
        self.prediction_dim = prediction_dim
        self.num_types = num_types
        self.confidence_head = nn.Sequential(
            nn.Linear(prediction_dim, prediction_dim // 4),
            nn.SiLU(),
            nn.Linear(prediction_dim // 4, 1),
            nn.Sigmoid(),
        )

    def forward(self, x: torch.Tensor) -> dict:
        type_preds = self.type_proj(x).view(x.shape[0], self.num_types, self.prediction_dim)
        confidence = self.confidence_head(type_preds.mean(dim=1))
        return {
            "type_predictions": type_preds,
            "confidence": confidence,
        }


class PredictionGenerator(nn.Module):
    def __init__(self, config: PredictionConfig, state_dim: int = 1024, memory_dim: int = 512):
        super().__init__()
        self.config = config

        self.state_memory_fusion = nn.Sequential(
            nn.Linear(state_dim + memory_dim, config.prediction_dim),
            nn.SiLU(),
            nn.Linear(config.prediction_dim, config.prediction_dim),
        )

        self.event_prediction_heads = nn.ModuleList(
            [
                PredictionHead(config.prediction_dim, config.prediction_dim, h)
                for h in config.prediction_horizon_steps
            ]
        )
        self.state_prediction_heads = nn.ModuleList(
            [
                PredictionHead(config.prediction_dim, state_dim, h)
                for h in config.prediction_horizon_steps
            ]
        )

        self.coding_prediction_heads = nn.ModuleList(
            [
                CodingPredictionHead(
                    config.prediction_dim, config.prediction_dim,
                    num_types=config.num_prediction_types,
                )
                for _ in config.prediction_horizon_steps
            ]
        )

        self.test_outcome_head = nn.Sequential(
            nn.Linear(config.prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )
        self.error_location_head = nn.Sequential(
            nn.Linear(config.prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )
        self.risk_prediction = nn.Sequential(
            nn.Linear(config.prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )
        self.decay_prediction = nn.Sequential(
            nn.Linear(config.prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )
        self.opportunity_prediction = nn.Sequential(
            nn.Linear(config.prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )

        self.maintenance_risk_head = nn.Sequential(
            nn.Linear(config.prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )

        self.prediction_norm = nn.RMSNorm(config.prediction_dim)

        self.prediction_queue = None
        self.max_predictions = config.max_predictions

    def init_prediction_queue(self, batch_size: int, device: torch.device) -> None:
        self.prediction_queue = {
            "predictions": torch.zeros(batch_size, self.max_predictions, self.config.prediction_dim, device=device),
            "confidences": torch.zeros(batch_size, self.max_predictions, 1, device=device),
            "target_times": torch.zeros(batch_size, self.max_predictions, device=device),
            "status": torch.zeros(batch_size, self.max_predictions, dtype=torch.long, device=device),
            "write_idx": torch.zeros(batch_size, dtype=torch.long, device=device),
        }

    def _enqueue_prediction(self, prediction: torch.Tensor, confidence: torch.Tensor, target_time: torch.Tensor) -> None:
        if self.prediction_queue is None:
            return
        batch_size = prediction.shape[0]
        for b in range(batch_size):
            idx = self.prediction_queue["write_idx"][b].item() % self.max_predictions
            self.prediction_queue["predictions"][b, idx] = prediction[b]
            self.prediction_queue["confidences"][b, idx] = confidence[b]
            self.prediction_queue["target_times"][b, idx] = target_time[b]
            self.prediction_queue["status"][b, idx] = 0
            self.prediction_queue["write_idx"][b] += 1

    def forward(
        self,
        state: torch.Tensor,
        activated_memory: torch.Tensor,
        current_time: Optional[torch.Tensor] = None,
    ) -> dict:
        fused = self.state_memory_fusion(torch.cat([state, activated_memory], dim=-1))
        fused = self.prediction_norm(fused)

        event_predictions = []
        state_predictions = []
        coding_predictions = []

        for head in self.event_prediction_heads:
            event_predictions.append(head(fused))

        for head in self.state_prediction_heads:
            state_predictions.append(head(fused))

        for head in self.coding_prediction_heads:
            coding_predictions.append(head(fused))

        test_outcome = self.test_outcome_head(fused)
        error_location = self.error_location_head(fused)
        risk = self.risk_prediction(fused)
        decay = self.decay_prediction(fused)
        opportunity = self.opportunity_prediction(fused)
        maintenance_risk = self.maintenance_risk_head(fused)

        if current_time is not None and self.training:
            for i, horizon in enumerate(self.config.prediction_horizon_steps):
                target_time = current_time + horizon
                self._enqueue_prediction(
                    event_predictions[i]["prediction"],
                    event_predictions[i]["confidence"],
                    target_time,
                )

        return {
            "event_predictions": event_predictions,
            "state_predictions": state_predictions,
            "coding_predictions": coding_predictions,
            "test_outcome": test_outcome,
            "error_location": error_location,
            "risk_prediction": risk,
            "decay_prediction": decay,
            "opportunity_prediction": opportunity,
            "maintenance_risk": maintenance_risk,
            "prediction_repr": fused,
        }
