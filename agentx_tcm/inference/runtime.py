import torch
from ..config import TCMConfig, ActionType, CodeEventType
from ..model.tcm_model import TCMModel

from typing import Optional, Dict, List


class CognitiveRuntime:
    def __init__(self, model: TCMModel, device: str = "cuda"):
        self.model = model
        self.device = device
        self.model.to(device)
        self.model.eval()

        self.current_state = None
        self.dynamics_hidden = None
        self.prediction_queue = []
        self.feedback_history = []
        self.step_count = 0
        self.memory_records = []
        self.consolidation_records = []

    def reset(self) -> None:
        self.current_state = None
        self.dynamics_hidden = None
        self.prediction_queue = []
        self.feedback_history = []
        self.step_count = 0
        self.memory_records = []
        self.consolidation_records = []

    def parse_event(
        self,
        event_type: CodeEventType,
        content: str,
        occurred_at: float,
        actor: str = "",
        target_ref: str = "",
        uncertainty: float = 0.0,
        value_signal: float = 0.0,
    ) -> Dict:
        return {
            "event_type": event_type,
            "content": content,
            "occurred_at": occurred_at,
            "actor": actor,
            "target_ref": target_ref,
            "uncertainty": uncertainty,
            "value_signal": value_signal,
        }

    def manage_prediction_records(self, predictions: Dict, current_time: float) -> List[Dict]:
        verifiable = []
        for pred in self.prediction_queue:
            if pred["wall_clock"] <= current_time:
                pred["status"] = "verifiable"
                verifiable.append(pred)
        return verifiable

    def manage_memory_index(self, memory_update_signal: Optional[torch.Tensor] = None) -> None:
        if memory_update_signal is not None:
            self.memory_records.append({
                "step": self.step_count,
                "signal_norm": memory_update_signal.norm().item(),
            })

    def manage_consolidation(self, consolidation_updates: Optional[Dict] = None) -> None:
        if consolidation_updates is not None:
            self.consolidation_records.append({
                "step": self.step_count,
                "updates": {k: v.shape if isinstance(v, torch.Tensor) else v
                           for k, v in consolidation_updates.items()},
            })

    def orchestrate_feedback(
        self,
        feedback_source: str,
        observed_state: torch.Tensor,
        attribution_context: torch.Tensor,
        time_distance: float,
    ) -> Dict:
        return {
            "feedback_source": feedback_source,
            "observed_state": observed_state,
            "attribution_context": attribution_context,
            "time_distance": time_distance,
        }


class TCMRuntime:
    def __init__(self, model: TCMModel, device: str = "cuda"):
        self.model = model
        self.device = device
        self.model.to(device)
        self.model.eval()

        self.cognitive = CognitiveRuntime(model, device)

        self.current_state = None
        self.dynamics_hidden = None
        self.prediction_queue = []
        self.feedback_history = []
        self.step_count = 0

        # T2c: slot↔event_id 映射（环形覆盖·单 batch=1 场景）
        # slot_to_event_id[slot_idx] = event_id (int) 或 None（未写入）
        max_slots = model.memory_field.config.max_working_traces
        self._max_working_trace_slots: int = max_slots
        self._slot_to_event_id: List[Optional[int]] = [None] * max_slots
        # 环形写指针（与 write_working_trace 的槽位分配保持同步）
        self._write_ptr: int = 0
        # 已写入的槽位数（未满时递增，满后固定为 max_slots）
        self._slots_filled: int = 0

    def reset(self) -> None:
        self.cognitive.reset()
        self.current_state = None
        self.dynamics_hidden = None
        self.prediction_queue = []
        self.feedback_history = []
        self.step_count = 0
        # 重置 slot 映射
        self._slot_to_event_id = [None] * self._max_working_trace_slots
        self._write_ptr = 0
        self._slots_filled = 0

    def _advance_write_ptr(self, event_id: Optional[int]) -> int:
        """记录本次写入的槽位，更新环形指针，返回写入的 slot_idx。

        write_working_trace 内部用 mask[b].sum() 作为写指针（clamp 到 max-1）。
        本方法镜像该逻辑：
          - slots_filled < max  →  写指针 = slots_filled（顺序填充）
          - slots_filled >= max →  写指针 = step_count % max（环形覆盖）
        两者都与 memory_field.write_working_trace 的槽位选择保持一致。
        """
        if self._slots_filled < self._max_working_trace_slots:
            slot_idx = self._slots_filled
            self._slots_filled += 1
        else:
            slot_idx = self._write_ptr

        self._slot_to_event_id[slot_idx] = event_id
        self._write_ptr = (slot_idx + 1) % self._max_working_trace_slots
        return slot_idx

    def get_slot_event_id(self, slot_idx: int) -> Optional[int]:
        """查询 slot_idx 对应的 event_id（出口召回时用）。"""
        if 0 <= slot_idx < self._max_working_trace_slots:
            return self._slot_to_event_id[slot_idx]
        return None

    @torch.no_grad()
    def step(
        self,
        input_ids: torch.Tensor,
        wall_clock: float,
        relative_time: float = 0.0,
        duration: float = 1.0,
        periodicity: float = 0.0,
        uncertainty: float = 0.0,
        value_signal: float = 0.0,
        event_type_ids: Optional[torch.Tensor] = None,
        goal: Optional[torch.Tensor] = None,
        constraint_mask: Optional[torch.Tensor] = None,
        repo_signal: Optional[torch.Tensor] = None,
        event_id: Optional[int] = None,  # T2c: 来自 ingestion 的 event_id
        write_trace: bool = True,         # T2c: 是否写入 working_trace（query 步骤可设 False）
    ) -> Dict:
        batch_size = input_ids.shape[0] if input_ids.dim() > 1 else 1
        if input_ids.dim() == 1:
            input_ids = input_ids.unsqueeze(0)

        seq_len = input_ids.shape[1]  # SEQ 维度，与 input_ids 对齐

        # 修复(T2b)：event_encoder 的 per-position 设计期望时间/价值信号为 (B, SEQ)。
        # 一条事件的标量属性（wall_clock/relative_time 等）broadcast 到该事件所有 token
        # 位置——语义上正确：同一事件的每个 token 共享相同的时间戳与价值权重。
        def _expand_scalar(val: float) -> torch.Tensor:
            return torch.full((batch_size, seq_len), val, dtype=torch.float32, device=self.device)

        wall_clock_t = _expand_scalar(wall_clock)
        relative_time_t = _expand_scalar(relative_time)
        duration_t = _expand_scalar(duration)
        periodicity_t = _expand_scalar(periodicity)
        uncertainty_t = _expand_scalar(uncertainty)
        value_signal_t = _expand_scalar(value_signal)

        # event_type_ids: ingestion 产出 (SEQ,) 或 (1, SEQ)，保证 (B, SEQ) 传入
        if event_type_ids is not None:
            if event_type_ids.dim() == 1:
                event_type_ids = event_type_ids.unsqueeze(0).expand(batch_size, -1)
            elif event_type_ids.shape[0] == 1 and batch_size > 1:
                event_type_ids = event_type_ids.expand(batch_size, -1)

        output = self.model(
            input_ids=input_ids,
            wall_clock=wall_clock_t,
            relative_time=relative_time_t,
            duration=duration_t,
            periodicity=periodicity_t,
            uncertainty=uncertainty_t,
            value_signal=value_signal_t,
            event_type_ids=event_type_ids,
            goal=goal,
            constraint_mask=constraint_mask,
            repo_signal=repo_signal,
            prev_state=self.current_state,
            dynamics_hidden=self.dynamics_hidden,
        )

        self.current_state = output["current_state"]
        self.dynamics_hidden = output["dynamics_hidden"]

        # T2c: 写入 working_trace buffer + 更新 slot↔event_id 映射
        if write_trace:
            event_repr = output.get("event_repr")
            if event_repr is None:
                # fallback: 用 current_state 作为 event_repr（形状兼容）
                event_repr = self.current_state
            self.model.memory_field.write_working_trace(event_repr, self.current_state)
            self._advance_write_ptr(event_id)

        action_type_ids = output["action_type_ids"]

        def _batch_value(tensor: torch.Tensor):
            values = tensor.detach().squeeze(-1).cpu().tolist()
            return values[0] if isinstance(values, list) and len(values) == 1 else values

        prediction = {
            "step": self.step_count,
            "wall_clock": wall_clock,
            "predictions": output.get("prediction_repr", None),
            "test_outcome": _batch_value(output["test_outcome"]),
            "error_location": _batch_value(output["error_location"]),
            "risk": _batch_value(output["risk_prediction"]),
            "opportunity": _batch_value(output["opportunity_prediction"]),
            "maintenance_risk": _batch_value(output["maintenance_risk"]),
            "confidence": _batch_value(output["confidence"]),
        }
        self.prediction_queue.append(prediction)

        self.cognitive.manage_prediction_records(prediction, wall_clock)
        self.cognitive.manage_memory_index(output.get("memory_update_signal"))

        self.step_count += 1

        return {
            "logits": output["logits"],
            "action": action_type_ids,
            "action_probs": output["action_probs"],
            "confidence": output["confidence"],
            "risk_level": output["risk_level"],
            "time_pressure": output["time_pressure"],
            "current_state": self.current_state,
            "activated_memory": output["activated_memory"],
            "attention_weights": output.get("attention_weights", {}),
            "prediction": prediction,
        }

    @torch.no_grad()
    def process_feedback(
        self,
        observed_state: torch.Tensor,
        attribution_context: torch.Tensor,
        time_distance: float,
        feedback_source_ids: Optional[torch.Tensor] = None,
    ) -> Dict:
        if self.current_state is None:
            return {"error": "No current state to process feedback against"}

        time_distance_t = torch.tensor([time_distance], device=self.device)

        output = self.model(
            input_ids=torch.zeros(1, 1, dtype=torch.long, device=self.device),
            wall_clock=torch.zeros(1, device=self.device),
            relative_time=torch.zeros(1, device=self.device),
            duration=torch.ones(1, device=self.device),
            periodicity=torch.zeros(1, device=self.device),
            uncertainty=torch.zeros(1, device=self.device),
            value_signal=torch.zeros(1, device=self.device),
            prev_state=self.current_state,
            observed_state=observed_state.unsqueeze(0) if observed_state.dim() == 1 else observed_state,
            attribution_context=attribution_context.unsqueeze(0) if attribution_context.dim() == 1 else attribution_context,
            time_distance=time_distance_t,
            feedback_source_ids=feedback_source_ids,
        )

        feedback_result = {
            "error_repr": output.get("error_repr", None),
            "error_type": output.get("error_type", None),
            "credit": output.get("credit", None),
            "state_update": output.get("state_update", None),
            "consolidation_updates": output.get("consolidation_updates", None),
        }

        self.feedback_history.append(feedback_result)

        if "state_update" in output and output["state_update"] is not None:
            self.current_state = self.current_state + output["state_update"]

        return feedback_result

    def check_predictions(self, current_time: float) -> List[Dict]:
        verified = []
        remaining = []
        for pred in self.prediction_queue:
            if pred["wall_clock"] <= current_time:
                pred["status"] = "verifiable"
                verified.append(pred)
            else:
                remaining.append(pred)
        self.prediction_queue = remaining
        return verified

    def get_state_summary(self) -> Dict:
        return {
            "step_count": self.step_count,
            "current_state_shape": self.current_state.shape if self.current_state is not None else None,
            "prediction_queue_size": len(self.prediction_queue),
            "feedback_history_size": len(self.feedback_history),
            "slots_filled": self._slots_filled,
            "slot_to_event_id": list(self._slot_to_event_id),
        }
