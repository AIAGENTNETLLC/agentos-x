import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import ConsolidationConfig, MemoryType


class ConsolidationEngine(nn.Module):
    def __init__(self, config: ConsolidationConfig, state_dim: int = 1024, memory_dim: int = 512, error_dim: int = 256):
        super().__init__()
        self.config = config

        self.episodic_to_semantic = nn.Sequential(
            nn.Linear(memory_dim * 2, config.consolidation_dim),
            nn.SiLU(),
            nn.Linear(config.consolidation_dim, memory_dim),
        )

        self.error_consolidation = nn.Sequential(
            nn.Linear(error_dim + memory_dim, config.consolidation_dim),
            nn.SiLU(),
            nn.Linear(config.consolidation_dim, memory_dim),
        )

        self.procedural_extraction = nn.Sequential(
            nn.Linear(memory_dim * 3, config.consolidation_dim),
            nn.SiLU(),
            nn.Linear(config.consolidation_dim, memory_dim),
        )

        self.value_update = nn.Sequential(
            nn.Linear(memory_dim + 1, config.consolidation_dim),
            nn.SiLU(),
            nn.Linear(config.consolidation_dim, memory_dim),
        )

        self.counterexample_consolidation = nn.Sequential(
            nn.Linear(error_dim + memory_dim, config.consolidation_dim),
            nn.SiLU(),
            nn.Linear(config.consolidation_dim, memory_dim),
        )

        self.counterexample_gate = nn.Sequential(
            nn.Linear(error_dim + memory_dim, 1),
            nn.Sigmoid(),
        )

        self.consolidation_gate = nn.Sequential(
            nn.Linear(state_dim + memory_dim, 1),
            nn.Sigmoid(),
        )

        self.confidence_update = nn.Sequential(
            nn.Linear(memory_dim + 1, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )

        self.supersede_head = nn.Sequential(
            nn.Linear(memory_dim * 2, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
            nn.Sigmoid(),
        )

        self.slow_parameter_buffer = None
        self.episodic_count = {}
        self.error_count = {}

    def init_slow_parameters(self, param_shape: tuple, device: torch.device) -> None:
        self.slow_parameter_buffer = torch.zeros(param_shape, device=device)

    def _consolidate_episodic_to_semantic(
        self,
        episodic_memory: torch.Tensor,
        existing_semantic: torch.Tensor,
        repetition_count: torch.Tensor,
    ) -> dict:
        threshold = self.config.episodic_to_semantic_threshold
        should_consolidate = repetition_count >= threshold

        if not should_consolidate.any():
            return {"semantic_update": None, "consolidated_mask": should_consolidate}

        combined = torch.cat([episodic_memory, existing_semantic], dim=-1)
        semantic_update = self.episodic_to_semantic(combined)

        return {
            "semantic_update": semantic_update,
            "consolidated_mask": should_consolidate,
        }

    def _consolidate_error_memory(
        self,
        error_repr: torch.Tensor,
        context_memory: torch.Tensor,
    ) -> torch.Tensor:
        combined = torch.cat([error_repr, context_memory], dim=-1)
        error_memory_update = self.error_consolidation(combined)
        return error_memory_update * self.config.error_consolidation_weight

    def _extract_procedural_memory(
        self,
        successful_episodes: torch.Tensor,
        goal_repr: torch.Tensor,
        action_repr: torch.Tensor,
    ) -> torch.Tensor:
        combined = torch.cat([successful_episodes, goal_repr, action_repr], dim=-1)
        return self.procedural_extraction(combined)

    def _update_value_weights(
        self,
        current_value: torch.Tensor,
        reward_signal: torch.Tensor,
    ) -> torch.Tensor:
        combined = torch.cat([current_value, reward_signal], dim=-1)
        value_update = self.value_update(combined)
        return current_value + self.config.value_update_rate * (value_update - current_value)

    def _consolidate_counterexample(
        self,
        error_repr: torch.Tensor,
        context_memory: torch.Tensor,
    ) -> dict:
        cex_gate = self.counterexample_gate(torch.cat([error_repr, context_memory], dim=-1))
        combined = torch.cat([error_repr, context_memory], dim=-1)
        counterexample_update = self.counterexample_consolidation(combined)
        return {
            "counterexample_update": counterexample_update * cex_gate,
            "counterexample_gate": cex_gate,
        }

    def forward(
        self,
        state: torch.Tensor,
        episodic_memory: torch.Tensor,
        semantic_memory: torch.Tensor,
        error_repr: Optional[torch.Tensor] = None,
        context_memory: Optional[torch.Tensor] = None,
        reward_signal: Optional[torch.Tensor] = None,
        repetition_count: Optional[torch.Tensor] = None,
        goal_repr: Optional[torch.Tensor] = None,
        action_repr: Optional[torch.Tensor] = None,
    ) -> dict:
        gate = self.consolidation_gate(torch.cat([state, episodic_memory], dim=-1))

        results = {"consolidation_gate": gate, "updates": {}}

        if repetition_count is not None:
            ep_result = self._consolidate_episodic_to_semantic(
                episodic_memory, semantic_memory, repetition_count
            )
            if ep_result["semantic_update"] is not None:
                results["updates"]["semantic"] = ep_result["semantic_update"] * gate
            results["updates"]["episodic_consolidated"] = ep_result["consolidated_mask"]

        if error_repr is not None and context_memory is not None:
            error_update = self._consolidate_error_memory(error_repr, context_memory)
            results["updates"]["error_memory"] = error_update * gate

            cex_result = self._consolidate_counterexample(error_repr, context_memory)
            results["updates"]["counterexample"] = cex_result["counterexample_update"] * gate
            results["updates"]["counterexample_gate"] = cex_result["counterexample_gate"]

        if goal_repr is not None and action_repr is not None:
            procedural_update = self._extract_procedural_memory(
                episodic_memory, goal_repr, action_repr
            )
            results["updates"]["procedural"] = procedural_update * gate

        if reward_signal is not None:
            value_update = self._update_value_weights(episodic_memory, reward_signal)
            results["updates"]["value"] = value_update

        if self.slow_parameter_buffer is not None and self.training:
            slow_update = gate.squeeze(-1).mean() * self.config.slow_parameter_update_rate
            results["slow_parameter_update_rate"] = slow_update

        return results
