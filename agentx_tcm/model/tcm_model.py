import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional, Dict

from ..config import TCMConfig, ActionType
from .event_encoder import TemporalEventEncoder
from .state_constructor import PresentStateConstructor
from .memory_field import TemporalMemoryField
from .prediction_generator import PredictionGenerator
from .action_selector import ActionSelector
from .feedback_integrator import FeedbackIntegrator
from .consolidation import ConsolidationEngine
from .temporal_dynamics import TemporalDynamicsUnit


class TCMLanguageHead(nn.Module):
    def __init__(self, hidden_size: int, vocab_size: int):
        super().__init__()
        self.head = nn.Sequential(
            nn.RMSNorm(hidden_size),
            nn.Linear(hidden_size, vocab_size),
        )

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        return self.head(x)


class TCMMultiSlotHead(nn.Module):
    """P4-2 细粒度多 token 监督头 — tied embedding 实现.

    输入: hidden_state [B, hidden_size]
    输出: multi_slot_logits [B, label_slots, vocab_size]

    对 next-event 的 label_slots=4 个 BPE token 各自做分类预测。

    tied embedding 实现（P4-2）:
      hidden → norm → slot_proj([B, hidden] → [B, label_slots, event_dim])
      → 与 token_embedding.weight.T [event_dim, vocab_size] 矩阵乘
      → logits [B, label_slots, vocab_size]

    复用 event encoder 的 token_embedding 权重，不新增大矩阵。
    参数量估算（mini hidden=256, event_dim=64, label_slots=4, vocab=8192）:
      slot_proj: 256 × (4×64) = 65536 ≈ 65K 参数（新增）
      embedding: 8192×256 (event encoder 共享，无新增)
      tied 矩阵乘: event_dim=64 → vocab=8192，权重 = embedding.weight[:, :event_dim].T (no new params)
    对比全 Linear: hidden × label_slots × vocab = 256 × 4 × 8192 = 8.4M，tied 方案仅新增 65K。
    """

    def __init__(
        self,
        hidden_size: int,
        vocab_size: int,
        event_dim: int,
        label_slots: int = 4,
    ):
        super().__init__()
        self.label_slots = label_slots
        self.vocab_size = vocab_size
        self.event_dim = event_dim
        self.norm = nn.RMSNorm(hidden_size)
        # 投影到 label_slots 个 event_dim 向量
        self.slot_proj = nn.Linear(hidden_size, label_slots * event_dim)
        # token_embedding 权重由外部 (TCMModel) 通过 set_embedding 注入，实现 tied embedding
        # 初始化为 None，forward 时校验
        self._embedding_weight: Optional[torch.Tensor] = None

    def set_embedding(self, weight: torch.Tensor) -> None:
        """注入 token_embedding.weight，实现 tied embedding（无新参数）。

        weight: [vocab_size, hidden_size] — event encoder 的 token embedding 权重
        tied 矩阵乘时取前 event_dim 列: weight[:, :event_dim].T [event_dim, vocab_size]
        """
        self._embedding_weight = weight

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        """x: [B, hidden_size] → [B, label_slots, vocab_size]."""
        normed = self.norm(x)                            # [B, hidden_size]
        B = normed.shape[0]
        slot_vecs = self.slot_proj(normed)               # [B, label_slots * event_dim]
        slot_vecs = slot_vecs.view(B, self.label_slots, self.event_dim)  # [B, label_slots, event_dim]

        if self._embedding_weight is not None:
            # tied: [B, label_slots, event_dim] × [event_dim, vocab_size] → [B, label_slots, vocab_size]
            # 取 embedding weight 前 event_dim 列（embedding weight shape: [vocab_size, hidden_size]）
            emb_w = self._embedding_weight[:, : self.event_dim]  # [vocab_size, event_dim]
            logits = torch.matmul(slot_vecs, emb_w.t())          # [B, label_slots, vocab_size]
        else:
            raise RuntimeError(
                "[TCMMultiSlotHead] _embedding_weight 未注入，"
                "请在 TCMModel.__init__ 调用 self.multi_slot_head.set_embedding(...)"
            )
        return logits


class TCMModel(nn.Module):
    def __init__(self, config: TCMConfig):
        super().__init__()
        self.config = config
        self.hidden_size = config.hidden_size

        self.event_encoder = TemporalEventEncoder(
            config.event_encoder,
            vocab_size=config.vocab_size,
            hidden_size=config.hidden_size,
        )

        self.temporal_dynamics = TemporalDynamicsUnit(
            config.temporal_dynamics,
            input_dim=config.event_encoder.event_dim,
        )

        self.state_constructor = PresentStateConstructor(
            config.state_constructor,
            event_dim=config.event_encoder.event_dim,
            hidden_size=config.hidden_size,
        )

        self.memory_field = TemporalMemoryField(
            config.memory_field,
            state_dim=config.state_constructor.state_dim,
            hidden_size=config.hidden_size,
        )

        self.prediction_generator = PredictionGenerator(
            config.prediction,
            state_dim=config.state_constructor.state_dim,
            memory_dim=config.memory_field.memory_dim,
        )

        self.action_selector = ActionSelector(
            config.action_selector,
            state_dim=config.state_constructor.state_dim,
            prediction_dim=config.prediction.prediction_dim,
        )

        self.feedback_integrator = FeedbackIntegrator(
            config.feedback,
            state_dim=config.state_constructor.state_dim,
            prediction_dim=config.prediction.prediction_dim,
        )

        self.consolidation_engine = ConsolidationEngine(
            config.consolidation,
            state_dim=config.state_constructor.state_dim,
            memory_dim=config.memory_field.memory_dim,
            error_dim=config.feedback.error_dim,
        )

        self.language_head = TCMLanguageHead(config.hidden_size, config.vocab_size)

        # P4-2: 细粒度多 token 监督头 — tied embedding 实现
        # label_slots=4 (output 端前 4 个 BPE token)，event_dim 与 event_encoder 一致
        self.multi_slot_head = TCMMultiSlotHead(
            hidden_size=config.hidden_size,
            vocab_size=config.vocab_size,
            event_dim=config.event_encoder.event_dim,
            label_slots=4,
        )
        # 注入 token_embedding 权重，实现 tied embedding（不新增大矩阵）
        self.multi_slot_head.set_embedding(self.event_encoder.token_embedding.weight)

        self.state_to_hidden = nn.Linear(config.state_constructor.state_dim, config.hidden_size)
        self.memory_to_hidden = nn.Linear(config.memory_field.memory_dim, config.hidden_size)

        self.hidden_norm = nn.RMSNorm(config.hidden_size)

        self._init_weights()

    def _init_weights(self):
        for module in self.modules():
            if isinstance(module, nn.Linear):
                nn.init.normal_(module.weight, mean=0.0, std=self.config.initializer_range)
                if module.bias is not None:
                    nn.init.zeros_(module.bias)
            elif isinstance(module, nn.Embedding):
                nn.init.normal_(module.weight, mean=0.0, std=self.config.initializer_range)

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
        goal: Optional[torch.Tensor] = None,
        constraint_mask: Optional[torch.Tensor] = None,
        repo_signal: Optional[torch.Tensor] = None,
        prev_state: Optional[torch.Tensor] = None,
        dynamics_hidden: Optional[torch.Tensor] = None,
        dt: Optional[torch.Tensor] = None,
        observed_state: Optional[torch.Tensor] = None,
        attribution_context: Optional[torch.Tensor] = None,
        time_distance: Optional[torch.Tensor] = None,
        feedback_source_ids: Optional[torch.Tensor] = None,
        repetition_count: Optional[torch.Tensor] = None,
        reward_signal: Optional[torch.Tensor] = None,
        labels: Optional[torch.Tensor] = None,
    ) -> Dict[str, torch.Tensor]:
        """TCMModel forward — P2-1 新输入/输出契约.

        输入张量 (必填):
          input_ids:      [B, S, T_event]  event 多 token 子序列 (T_event=4: type/actor/content/meta)
                          兼容旧 [B, S] (T_event=1, encoder 内自动 unsqueeze)
          wall_clock:     [B, S]           归一化 wall-clock 时间戳
          relative_time:  [B, S]           序列内相对时间 (sequence_index)
          duration:       [B, S]           event 持续时长
          periodicity:    [B, S]           周期性标记
          uncertainty:    [B, S]           不确定性信号
          value_signal:   [B, S]           价值信号

        输入张量 (可选):
          event_type_ids: [B, S]           event 类型枚举 id（CodeEventType → int）
          labels:         [B]              next-event type token（交叉熵预测目标）
          其余可选张量同旧契约（goal/constraint_mask/repo_signal/prev_state 等）

        输出 dict 关键字段:
          logits:          [B, vocab_size]  next-event 预测 logit（P2-2 监督头读此字段）
          event_repr:      [B, S, event_dim] event 级别 pooled 表示（P2-2 可读）
          current_state:   [B, state_dim]   当前时刻状态向量
          activated_memory:[B, memory_dim]  激活的记忆向量
          dynamics_hidden: [B, hidden_dim]  时序动力学隐状态（跨步传递）
          confidence:      [B, ...]
          prediction_repr: [B, prediction_dim]
          （其余字段同旧契约）
        """
        event_repr = self.event_encoder(
            input_ids=input_ids,
            wall_clock=wall_clock,
            relative_time=relative_time,
            duration=duration,
            periodicity=periodicity,
            uncertainty=uncertainty,
            value_signal=value_signal,
            event_type_ids=event_type_ids,
        )

        dynamics_out = self.temporal_dynamics(event_repr, dynamics_hidden, dt)
        temporal_repr = dynamics_out["output"]
        new_dynamics_hidden = dynamics_out["hidden_state"]

        state_result = self.state_constructor(
            event_repr=temporal_repr,
            prev_state=prev_state,
            goal=goal,
            constraint_mask=constraint_mask,
            repo_signal=repo_signal,
        )
        current_state = state_result["state"]

        memory_result = self.memory_field(current_state)
        activated_memory = memory_result["activated_memory"]

        prediction_result = self.prediction_generator(current_state, activated_memory, wall_clock)

        action_result = self.action_selector(
            state=current_state,
            prediction_repr=prediction_result["prediction_repr"],
            goal=goal,
            risk_level=state_result["risk_level"],
            time_pressure=state_result["time_pressure"],
        )

        feedback_result = None
        if observed_state is not None and attribution_context is not None and time_distance is not None:
            feedback_result = self.feedback_integrator(
                observed_state=observed_state,
                predicted_state=prediction_result["prediction_repr"],
                attribution_context=attribution_context,
                time_distance=time_distance,
                prev_state=current_state,
                feedback_source_ids=feedback_source_ids,
            )

        consolidation_result = None
        if feedback_result is not None:
            consolidation_result = self.consolidation_engine(
                state=current_state,
                episodic_memory=activated_memory,
                semantic_memory=self.memory_field.semantic_memory.mean(dim=1).expand(input_ids.shape[0], -1),
                error_repr=feedback_result["error_repr"],
                context_memory=activated_memory,
                reward_signal=reward_signal,
                repetition_count=repetition_count,
            )

        hidden_state = self.state_to_hidden(current_state) + self.memory_to_hidden(activated_memory)
        hidden_state = self.hidden_norm(hidden_state)

        logits = self.language_head(hidden_state)

        # P2-2: 细粒度多 token 监督 — [B, T_EVENT, vocab_size]
        multi_slot_logits = self.multi_slot_head(hidden_state)

        result = {
            "logits": logits,
            "multi_slot_logits": multi_slot_logits,
            "event_repr": event_repr,
            "current_state": current_state,
            "activated_memory": activated_memory,
            "dynamics_hidden": new_dynamics_hidden,
            "confidence": state_result["confidence"],
            "time_pressure": state_result["time_pressure"],
            "risk_level": state_result["risk_level"],
            "action_logits": action_result["action_logits"],
            "action_probs": action_result["action_probs"],
            "action_values": action_result["action_values"],
            "selected_action": action_result["selected_action"],
            "action_type_ids": action_result["action_type_ids"],
            "action_log_prob": action_result["log_prob"],
            "prediction_repr": prediction_result["prediction_repr"],
            "event_predictions": prediction_result["event_predictions"],
            "state_predictions": prediction_result["state_predictions"],
            "coding_predictions": prediction_result["coding_predictions"],
            "test_outcome": prediction_result["test_outcome"],
            "error_location": prediction_result["error_location"],
            "risk_prediction": prediction_result["risk_prediction"],
            "decay_prediction": prediction_result["decay_prediction"],
            "opportunity_prediction": prediction_result["opportunity_prediction"],
            "maintenance_risk": prediction_result["maintenance_risk"],
            "memory_attention": memory_result["attention_weights"],
        }

        if feedback_result is not None:
            result["error_repr"] = feedback_result["error_repr"]
            result["error_type"] = feedback_result["error_type"]
            result["credit"] = feedback_result["credit"]
            result["state_update"] = feedback_result["state_update"]
            result["memory_update_signal"] = feedback_result["memory_update_signal"]

        if consolidation_result is not None:
            result["consolidation_gate"] = consolidation_result["consolidation_gate"]
            result["consolidation_updates"] = consolidation_result["updates"]

        if labels is not None:
            result["labels"] = labels

        return result

    def get_num_params(self, non_embedding: bool = True) -> int:
        total = sum(p.numel() for p in self.parameters())
        if non_embedding:
            embedding_params = sum(
                p.numel()
                for module in self.modules()
                if isinstance(module, nn.Embedding)
                for p in module.parameters()
            )
            return total - embedding_params
        return total
