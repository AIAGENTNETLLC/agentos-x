import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import LossWeightsConfig

# _T_EVENT: output 端 multi_slot_head 监督的 label token 数（前 4 个 BPE token），与 episode_dataset._LABEL_SLOTS 一致
# 注意: input 端 T_EVENT=64（BPE 序列长度），output 端只监督前 4 个 BPE token。
_T_EVENT: int = 4


class EventPredictionLoss(nn.Module):
    def __init__(self, prediction_dim: int = 512):
        super().__init__()
        self.proj = nn.Linear(prediction_dim, prediction_dim)

    def forward(
        self,
        predicted: torch.Tensor,
        target: torch.Tensor,
        confidence: torch.Tensor,
    ) -> torch.Tensor:
        pred_proj = self.proj(predicted)
        target_norm = F.normalize(target, dim=-1)
        pred_norm = F.normalize(pred_proj, dim=-1)
        cosine_sim = (pred_norm * target_norm).sum(dim=-1)
        loss = (1.0 - cosine_sim) * confidence.squeeze(-1)
        return loss.mean()


class StateTransitionLoss(nn.Module):
    def __init__(self, state_dim: int = 1024):
        super().__init__()
        self.proj = nn.Linear(state_dim, state_dim)

    def forward(
        self,
        predicted_state: torch.Tensor,
        target_state: torch.Tensor,
    ) -> torch.Tensor:
        pred_proj = self.proj(predicted_state)
        return F.mse_loss(pred_proj, target_state)


class TestOutcomeLoss(nn.Module):
    def __init__(self, prediction_dim: int = 512):
        super().__init__()
        self.classifier = nn.Linear(prediction_dim, 2)

    def forward(
        self,
        test_outcome_pred: torch.Tensor,
        outcome_label: torch.Tensor,
    ) -> torch.Tensor:
        if test_outcome_pred.shape[-1] == 1:
            pred = test_outcome_pred.squeeze(-1).clamp(1e-6, 1.0 - 1e-6)
            return F.binary_cross_entropy(pred, outcome_label.float().view_as(pred))
        if test_outcome_pred.shape[-1] == 2:
            return F.cross_entropy(test_outcome_pred, outcome_label.long())
        logits = self.classifier(test_outcome_pred)
        return F.cross_entropy(logits, outcome_label.long())


class ErrorLocalizationLoss(nn.Module):
    def __init__(self, prediction_dim: int = 512):
        super().__init__()
        self.locator = nn.Sequential(
            nn.Linear(prediction_dim, 256),
            nn.SiLU(),
            nn.Linear(256, 1),
        )

    def forward(
        self,
        error_location_repr: torch.Tensor,
        location_label: torch.Tensor,
    ) -> torch.Tensor:
        if error_location_repr.shape[-1] == 1:
            pred = error_location_repr.clamp(1e-6, 1.0 - 1e-6)
        else:
            pred = torch.sigmoid(self.locator(error_location_repr))
        pred = pred.squeeze(-1)
        return F.binary_cross_entropy(pred, location_label.float().view_as(pred))


class MemoryRetrievalLoss(nn.Module):
    def __init__(self, memory_dim: int = 512):
        super().__init__()
        self.proj = nn.Linear(memory_dim, memory_dim)

    def forward(
        self,
        retrieved: torch.Tensor,
        target_memory: torch.Tensor,
        relevance: torch.Tensor,
    ) -> torch.Tensor:
        pred_proj = self.proj(retrieved)
        target_norm = F.normalize(target_memory, dim=-1)
        pred_norm = F.normalize(pred_proj, dim=-1)
        sim = (pred_norm * target_norm).sum(dim=-1)
        loss = (1.0 - sim) * relevance.squeeze(-1)
        return loss.mean()


class TemporalOrderingLoss(nn.Module):
    def __init__(self, hidden_dim: int = 256):
        super().__init__()
        self.order_classifier = nn.Sequential(
            nn.Linear(hidden_dim * 2, hidden_dim),
            nn.SiLU(),
            nn.Linear(hidden_dim, 3),
        )

    def forward(
        self,
        event_a: torch.Tensor,
        event_b: torch.Tensor,
        order_label: torch.Tensor,
    ) -> torch.Tensor:
        combined = torch.cat([event_a, event_b], dim=-1)
        logits = self.order_classifier(combined)
        return F.cross_entropy(logits, order_label)


class CreditAssignmentLoss(nn.Module):
    def __init__(self, attribution_dim: int = 256):
        super().__init__()
        self.credit_proj = nn.Linear(attribution_dim, 1)

    def forward(
        self,
        credit: torch.Tensor,
        actual_causality: torch.Tensor,
    ) -> torch.Tensor:
        predicted_causality = torch.sigmoid(self.credit_proj(credit))
        pred = predicted_causality.squeeze(-1)
        return F.binary_cross_entropy(pred, actual_causality.float().view_as(pred))


class UncertaintyCalibrationLoss(nn.Module):
    def __init__(self):
        super().__init__()

    def forward(
        self,
        predicted_confidence: torch.Tensor,
        actual_correctness: torch.Tensor,
    ) -> torch.Tensor:
        confidence = predicted_confidence.squeeze(-1).clamp(1e-6, 1.0 - 1e-6)
        return F.binary_cross_entropy(confidence, actual_correctness.float().view_as(confidence))


class ActionSelectionLoss(nn.Module):
    def __init__(self):
        super().__init__()

    def forward(
        self,
        action_log_prob: Optional[torch.Tensor],
        action_values: torch.Tensor,
        action_logits: Optional[torch.Tensor] = None,
        action_label: Optional[torch.Tensor] = None,
        advantage: Optional[torch.Tensor] = None,
    ) -> torch.Tensor:
        if action_label is not None and action_logits is not None:
            return F.cross_entropy(action_logits, action_label.long().view(-1))
        if action_log_prob is None:
            return action_values.squeeze(-1).pow(2).mean()
        if advantage is None:
            advantage = action_values.squeeze(-1) - action_values.squeeze(-1).mean()
        advantage = (advantage - advantage.mean()) / (advantage.std() + 1e-8)
        policy_loss = -action_log_prob * advantage.detach()
        value_loss = F.mse_loss(action_values.squeeze(-1), advantage.detach() + action_values.squeeze(-1).detach().mean())
        return policy_loss.mean() + 0.5 * value_loss


class ConsolidationQualityLoss(nn.Module):
    def __init__(self, memory_dim: int = 512):
        super().__init__()
        self.quality_proj = nn.Linear(memory_dim, 1)

    def forward(
        self,
        consolidated_memory: torch.Tensor,
        quality_label: torch.Tensor,
    ) -> torch.Tensor:
        quality_pred = torch.sigmoid(self.quality_proj(consolidated_memory))
        pred = quality_pred.squeeze(-1)
        return F.binary_cross_entropy(pred, quality_label.float().view_as(pred))


class BehaviorPreservationLoss(nn.Module):
    def __init__(self, state_dim: int = 1024):
        super().__init__()
        self.behavior_proj = nn.Linear(state_dim, state_dim)

    def forward(
        self,
        current_state: torch.Tensor,
        reference_state: torch.Tensor,
        behavior_mask: Optional[torch.Tensor] = None,
    ) -> torch.Tensor:
        curr_proj = self.behavior_proj(current_state)
        ref_proj = self.behavior_proj(reference_state)
        diff = F.mse_loss(curr_proj, ref_proj, reduction="none")
        if behavior_mask is not None:
            diff = diff * behavior_mask
        return diff.mean()


class EnergyTimeCostLoss(nn.Module):
    def __init__(self):
        super().__init__()

    def forward(
        self,
        time_pressure: torch.Tensor,
        risk_level: torch.Tensor,
        action_probs: torch.Tensor,
    ) -> torch.Tensor:
        entropy = -(action_probs * (action_probs + 1e-8).log()).sum(dim=-1)
        cost = time_pressure.squeeze(-1) * (1.0 - entropy / action_probs.shape[-1])
        cost = cost + risk_level.squeeze(-1) * 0.1
        return cost.mean()


class MaintenanceRiskLoss(nn.Module):
    def __init__(self, prediction_dim: int = 512):
        super().__init__()
        self.risk_proj = nn.Sequential(
            nn.Linear(prediction_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
        )

    def forward(
        self,
        maintenance_risk_repr: torch.Tensor,
        risk_label: torch.Tensor,
    ) -> torch.Tensor:
        if maintenance_risk_repr.shape[-1] == 1:
            pred = maintenance_risk_repr.clamp(1e-6, 1.0 - 1e-6)
        else:
            pred = torch.sigmoid(self.risk_proj(maintenance_risk_repr))
        pred = pred.squeeze(-1)
        return F.binary_cross_entropy(pred, risk_label.float().view_as(pred))


class MultiSlotLMLoss(nn.Module):
    """P2-2 细粒度多 token 监督 — 解 LM loss 水分问题.

    问题根因: 当前监督只预测 next-event 的 event_type 首 token,
    工程序列 type 分布高度可预测 (COMMAND 47% / OBSERVATION 37%),
    模型靠记忆型偏置打到 loss≈0.02, 没理解 event 内容。

    解法: 对 next-event 的完整 4 槽 label_tokens [B, T_EVENT] 计算
    per-slot 交叉熵, 再取均值。每槽来自不同命名空间 (type/actor/
    content/meta), 碰撞率低, 整体难度显著高于单 token。

    label 来源: collate 已输出 label_tokens [B, T_EVENT] (由
    EpisodeSequenceDataset._event_to_tokens 生成), train_t3d.py
    已解除 drop, 经 loss_target_keys 流入 loss 计算。

    接入 forward 输出: model 需在 tcm_model.py 里新增
    multi_slot_logits [B, T_EVENT, vocab_size], 由
    TCMMultiSlotHead(hidden → T_EVENT × vocab_size) 产出。
    (未提供时本 loss 不激活, 向后兼容。)
    """

    def __init__(self, t_event: int = _T_EVENT):
        super().__init__()
        self.t_event = t_event
        self._ce = nn.CrossEntropyLoss(ignore_index=-100)

    def forward(
        self,
        multi_slot_logits: torch.Tensor,   # [B, T_EVENT, vocab_size]
        label_tokens: torch.Tensor,         # [B, T_EVENT]
    ) -> torch.Tensor:
        """每槽独立 cross-entropy, 取 T_EVENT 个槽的均值."""
        B, T, V = multi_slot_logits.shape
        # [B*T, V] vs [B*T]
        logits_flat = multi_slot_logits.reshape(B * T, V)
        labels_flat = label_tokens.reshape(B * T)
        return self._ce(logits_flat, labels_flat)


class MemoryRetrievalContrastiveLoss(nn.Module):
    """P4-2 记忆检索对比监督 — 改用 event_type_ids 判正样本（修复 BPE 后首 token 趋同问题）.

    P4-2 修复根因:
      BPE 编码后 label_tokens[:,0] 是 next-event 文本的 BPE 首 token。
      BPE 对 event_type 字符串（如 "OBSERVATION"）产生的首 token 趋同
      （例如 "OB" / "CO" 等字节级前缀），不再是有效的 event_type 区分信号。
      → 改用 event_type_ids（枚举 5 类 int，独立字段，与 BPE 编码无关）判正负样本。

    正样本判定（P4-2 后）:
      event_type_ids [B] 相同的 batch 内对视为正样本（来自同类型 event 的序列，
      应激活相似记忆模式）；不同 event_type 为负样本。

    forward 签名变化:
      P2-2: forward(activated_memory, label_tokens)
      P4-2: forward(activated_memory, label_tokens, event_type_ids)
      label_tokens 保留以便 TCMLoss.forward 现有调用不崩溃（忽略其值），
      event_type_ids 新增必填（None 时回退到 label_tokens[:,0] 旧行为）。

    接入 forward 输出: activated_memory [B, memory_dim]。
    """

    def __init__(self, memory_dim: int = 512, temperature: float = 0.1):
        super().__init__()
        self.proj = nn.Linear(memory_dim, memory_dim)
        self.temperature = temperature

    def forward(
        self,
        activated_memory: torch.Tensor,                  # [B, memory_dim]
        label_tokens: torch.Tensor,                      # [B, 4] — 保留兼容，P4-2 不再用首槽判类型
        event_type_ids: Optional[torch.Tensor] = None,   # [B] — 枚举 int，P4-2 主判据
    ) -> torch.Tensor:
        B = activated_memory.shape[0]
        if B < 2:
            # batch size 太小, 对比无意义, 返回零
            return activated_memory.sum() * 0.0

        mem_proj = self.proj(activated_memory)                  # [B, memory_dim]
        mem_norm = F.normalize(mem_proj, dim=-1)                # [B, memory_dim]

        # 相似矩阵 [B, B]
        sim = torch.mm(mem_norm, mem_norm.t()) / self.temperature  # [B, B]

        # 正样本掩码: P4-2 — 用 event_type_ids（枚举）判同类型
        # 回退: event_type_ids 未提供时使用 label_tokens[:,0]（旧行为，仅用于调试）
        if event_type_ids is not None:
            type_key = event_type_ids                           # [B], int 枚举
        else:
            type_key = label_tokens[:, 0]                       # [B], 回退旧行为

        same_type = (type_key.unsqueeze(0) == type_key.unsqueeze(1)).float()  # [B, B]
        # 对角线 (自身) 排除
        diag_mask = torch.eye(B, device=activated_memory.device, dtype=torch.bool)
        same_type = same_type.masked_fill(diag_mask, 0.0)

        # 若某行完全无正样本 (batch 里该 type 唯一), 跳过这行
        has_positive = same_type.sum(dim=1) > 0                 # [B]
        if not has_positive.any():
            return activated_memory.sum() * 0.0

        # 逐行 InfoNCE: log(sum_pos exp(sim)) - log(sum_all exp(sim))
        # 数值稳定: 减去行最大值
        sim_max = sim.detach().max(dim=1, keepdim=True).values
        exp_sim = (sim - sim_max).exp()

        # 排除对角线 (自身不参与对比)
        exp_sim = exp_sim.masked_fill(diag_mask, 0.0)

        pos_sum = (exp_sim * same_type).sum(dim=1)              # [B]
        all_sum = exp_sim.sum(dim=1)                            # [B]

        # 仅对有正样本的行计算 loss
        eps = 1e-8
        row_loss = -(pos_sum / (all_sum + eps) + eps).log()     # [B]
        row_loss = row_loss * has_positive.float()

        return row_loss.sum() / (has_positive.float().sum() + eps)


class ValueSignalLoss(nn.Module):
    """P2-2 价值信号监督 — kent 强调: 用户说的最重要 + 关键词权重 = value memory.

    设计: 用 collate 已输出的 value_signal [B, S] 字段作为每个 event 位置的
    价值目标; 从 event_repr [B, S, event_dim] 投影到标量预测,
    对最后一个非 pad 位置 (即 label_event 对应的上下文末帧) 计算 MSE。
    高 value_signal 的 event 对模型应赋予更多注意力权重 → 监督逼出这条归因路径。

    label 来源: value_signal [B, S] 来自 collate (已在 model_inputs 里流入 forward,
    同时在 loss_targets 里暴露末位 value_signal 作为回归目标)。
    接入 forward 输出: event_repr [B, S, event_dim] + 序列末帧聚合。

    实现: 取 event_repr 沿 S 维度的最后一帧 (即看到最后一个输入 event 后的表示)
    做标量回归, 目标为 value_signal 序列的均值 (对 episode 整体价值的近似)。
    """

    def __init__(self, event_dim: int = 512):
        super().__init__()
        self.value_head = nn.Sequential(
            nn.Linear(event_dim, 64),
            nn.SiLU(),
            nn.Linear(64, 1),
        )

    def forward(
        self,
        event_repr: torch.Tensor,      # [B, S, event_dim]
        value_signal: torch.Tensor,    # [B, S]  — 每步价值信号
    ) -> torch.Tensor:
        # 取序列末帧作为聚合表示 (已见所有输入 event 后的状态)
        last_repr = event_repr[:, -1, :]                        # [B, event_dim]
        pred_value = self.value_head(last_repr).squeeze(-1)     # [B]

        # 目标: value_signal 沿序列维度的均值, 作为本 episode 的整体价值标量
        target_value = value_signal.mean(dim=-1)                # [B]

        return F.mse_loss(pred_value, target_value)


class TCMLoss(nn.Module):
    def __init__(self, config: LossWeightsConfig, state_dim: int = 1024, prediction_dim: int = 512,
                 memory_dim: int = 512, attribution_dim: int = 256, vocab_size: int = 128000,
                 event_dim: int = 512):
        super().__init__()
        self.weights = config

        self.event_prediction = EventPredictionLoss(prediction_dim)
        self.state_transition = StateTransitionLoss(state_dim)
        self.test_outcome = TestOutcomeLoss(prediction_dim)
        self.error_localization = ErrorLocalizationLoss(prediction_dim)
        self.memory_retrieval = MemoryRetrievalLoss(memory_dim)
        self.temporal_ordering = TemporalOrderingLoss(prediction_dim)
        self.credit_assignment = CreditAssignmentLoss(attribution_dim)
        self.uncertainty_calibration = UncertaintyCalibrationLoss()
        self.action_selection = ActionSelectionLoss()
        self.consolidation_quality = ConsolidationQualityLoss(memory_dim)
        self.behavior_preservation = BehaviorPreservationLoss(state_dim)
        self.maintenance_risk = MaintenanceRiskLoss(prediction_dim)
        self.energy_time_cost = EnergyTimeCostLoss()

        self.language_loss = nn.CrossEntropyLoss(ignore_index=-100)

        # P2-2 新增监督头
        self.multi_slot_lm = MultiSlotLMLoss(t_event=_T_EVENT)
        self.memory_retrieval_contrastive = MemoryRetrievalContrastiveLoss(
            memory_dim=memory_dim
        )
        self.value_signal_loss = ValueSignalLoss(event_dim=event_dim)

    def forward(
        self,
        model_output: dict,
        labels: Optional[torch.Tensor] = None,
        target_event: Optional[torch.Tensor] = None,
        target_state: Optional[torch.Tensor] = None,
        test_outcome_label: Optional[torch.Tensor] = None,
        error_location_label: Optional[torch.Tensor] = None,
        target_memory: Optional[torch.Tensor] = None,
        memory_relevance: Optional[torch.Tensor] = None,
        order_labels: Optional[torch.Tensor] = None,
        actual_causality: Optional[torch.Tensor] = None,
        actual_correctness: Optional[torch.Tensor] = None,
        action_label: Optional[torch.Tensor] = None,
        advantage: Optional[torch.Tensor] = None,
        quality_label: Optional[torch.Tensor] = None,
        reference_state: Optional[torch.Tensor] = None,
        behavior_mask: Optional[torch.Tensor] = None,
        maintenance_risk_label: Optional[torch.Tensor] = None,
        # P2-2 新增监督标签
        label_tokens: Optional[torch.Tensor] = None,    # [B, 4] next-event 前 4 个 BPE token
        value_signal: Optional[torch.Tensor] = None,    # [B, S] 来自 collate (model_inputs 侧传入)
        # P4-2 新增: event_type_ids 用于 retrieval 正样本判定（替换 BPE 首 token 旧判据）
        event_type_ids: Optional[torch.Tensor] = None,  # [B, S] — 取末位样本的 event_type_id 判正负
    ) -> dict:
        losses = {}

        if labels is None:
            labels = model_output.get("labels")
        if labels is not None and "logits" in model_output:
            logits = model_output["logits"]
            if logits.dim() == 3:
                losses["language_modeling"] = self.weights.language_modeling * self.language_loss(
                    logits.reshape(-1, logits.shape[-1]),
                    labels.reshape(-1),
                )
            else:
                losses["language_modeling"] = self.weights.language_modeling * self.language_loss(logits, labels)

        if target_event is not None and "event_predictions" in model_output:
            ep = model_output["event_predictions"][0]
            losses["event_prediction"] = self.weights.event_prediction * self.event_prediction(
                ep["prediction"], target_event, ep["confidence"]
            )

        if target_state is not None and "state_predictions" in model_output:
            sp = model_output["state_predictions"][0]
            losses["state_transition"] = self.weights.state_transition * self.state_transition(
                sp["prediction"], target_state
            )

        if test_outcome_label is not None and "test_outcome" in model_output:
            losses["test_outcome"] = self.weights.test_outcome * self.test_outcome(
                model_output["test_outcome"], test_outcome_label
            )

        if error_location_label is not None and "error_location" in model_output:
            losses["error_localization"] = self.weights.error_localization * self.error_localization(
                model_output["error_location"], error_location_label
            )

        if target_memory is not None and "activated_memory" in model_output:
            relevance = memory_relevance if memory_relevance is not None else torch.ones(
                target_memory.shape[0], 1, device=target_memory.device
            )
            losses["memory_retrieval"] = self.weights.memory_retrieval * self.memory_retrieval(
                model_output["activated_memory"], target_memory, relevance
            )

        if order_labels is not None and "event_repr" in model_output:
            event_repr = model_output["event_repr"]
            if event_repr.shape[0] >= 2:
                losses["temporal_ordering"] = self.weights.temporal_ordering * self.temporal_ordering(
                    event_repr[:-1], event_repr[1:], order_labels
                )

        if actual_causality is not None and "credit" in model_output:
            losses["credit_assignment"] = self.weights.credit_assignment * self.credit_assignment(
                model_output["credit"], actual_causality
            )

        if actual_correctness is not None and "confidence" in model_output:
            losses["uncertainty_calibration"] = self.weights.uncertainty_calibration * self.uncertainty_calibration(
                model_output["confidence"], actual_correctness
            )

        if action_label is not None or "action_log_prob" in model_output:
            losses["action_selection"] = self.weights.action_selection * self.action_selection(
                model_output.get("action_log_prob"),
                model_output["action_values"],
                model_output.get("action_logits"),
                action_label,
                advantage,
            )

        if quality_label is not None and "activated_memory" in model_output:
            losses["consolidation_quality"] = self.weights.consolidation_quality * self.consolidation_quality(
                model_output["activated_memory"], quality_label
            )

        if reference_state is not None and "current_state" in model_output:
            losses["behavior_preservation"] = self.weights.behavior_preservation * self.behavior_preservation(
                model_output["current_state"], reference_state, behavior_mask
            )

        if maintenance_risk_label is not None and "prediction_repr" in model_output:
            losses["maintenance_risk"] = self.weights.maintenance_risk * self.maintenance_risk(
                model_output["prediction_repr"], maintenance_risk_label
            )

        if "time_pressure" in model_output and "action_probs" in model_output:
            losses["energy_time_cost"] = self.weights.energy_time_cost * self.energy_time_cost(
                model_output["time_pressure"],
                model_output["risk_level"],
                model_output["action_probs"],
            )

        # ── P2-2 监督头 ────────────────────────────────────────────────────────

        # 1. 细粒度多 token 监督 (解 LM loss 水分)
        #    label_tokens: [B, T_EVENT] — next-event 完整 4 槽, 来自 loss_targets
        #    multi_slot_logits: [B, T_EVENT, vocab_size] — 来自 TCMMultiSlotHead
        if label_tokens is not None and "multi_slot_logits" in model_output:
            losses["multi_slot_lm"] = self.weights.multi_slot_lm * self.multi_slot_lm(
                model_output["multi_slot_logits"], label_tokens
            )

        # 2. 记忆检索对比监督 (逼出 no_memory ablation 贡献)
        #    P4-2: 正负样本由 event_type_ids（枚举）在 batch 内构造
        #    activated_memory: [B, memory_dim]
        if label_tokens is not None and "activated_memory" in model_output:
            # event_type_ids 来自 batch 的 model_input 字段 [B, S]；取最后一步位置的类型
            # 作为"当前序列的 next-event 类型"的近似（实际 next-event 不在 model 输入里）
            # 若 event_type_ids 未传入则回退到 label_tokens[:,0] 旧判据
            batch_event_type_ids: Optional[torch.Tensor] = None
            if event_type_ids is not None:
                # [B, S] → 取最后一步 [B]（序列末尾 = 最近输入 event 的类型，closest proxy）
                batch_event_type_ids = event_type_ids[:, -1]
            losses["memory_retrieval_contrastive"] = (
                self.weights.memory_retrieval_contrastive
                * self.memory_retrieval_contrastive(
                    model_output["activated_memory"],
                    label_tokens,
                    event_type_ids=batch_event_type_ids,
                )
            )

        # 3. 价值信号监督 (kent: 用户说的最重要 + 关键词权重 = value memory)
        #    value_signal: [B, S] — 来自 collate, 在 train_t3d.py 里作为 loss_target 传入
        #    event_repr: [B, S, event_dim]
        if value_signal is not None and "event_repr" in model_output:
            ev_repr = model_output["event_repr"]
            if ev_repr.dim() == 3 and ev_repr.shape[1] > 0:
                losses["value_signal"] = self.weights.value_signal * self.value_signal_loss(
                    ev_repr, value_signal
                )

        if losses:
            total_loss = sum(losses.values())
        else:
            first_tensor = next((v for v in model_output.values() if isinstance(v, torch.Tensor)), None)
            device = first_tensor.device if first_tensor is not None else "cpu"
            total_loss = torch.zeros((), device=device, requires_grad=True)
        losses["total"] = total_loss

        return losses
