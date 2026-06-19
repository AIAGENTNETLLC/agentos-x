import os
import json
import time
import types
from dataclasses import dataclass, field
from typing import Optional, List, Dict

import torch
from torch.utils.data import DataLoader

from ..config import (
    TCMConfig, GoNoGoStatus, GoNoGoCriterion, AutoTrainConfig,
)
from ..model.tcm_model import TCMModel
from .losses import TCMLoss
from .data import EvaluationRun, ModelCheckpoint


@dataclass
class AblationConfig:
    name: str
    disable_memory: bool = False
    disable_prediction: bool = False
    disable_feedback: bool = False
    disable_consolidation: bool = False
    disable_credit_assignment: bool = False
    disable_temporal_dynamics: bool = False


@dataclass
class EvalResult:
    evaluation_run_id: str
    model_checkpoint_id: str
    metrics: Dict
    baseline_id: str = ""
    ablation_id: str = ""
    benchmark_suite_id: str = "default"
    go_no_go_status: GoNoGoStatus = GoNoGoStatus.PENDING
    failure_cases: List[str] = field(default_factory=list)
    ablation_results: Dict = field(default_factory=dict)
    elapsed_seconds: float = 0.0


class TCMEvaluator:
    def __init__(
        self,
        config: TCMConfig,
        auto_train_config: AutoTrainConfig,
        device: str = "cpu",
    ):
        self.config = config
        self.auto_train_config = auto_train_config
        self.device = device

    @torch.no_grad()
    def evaluate(
        self,
        model: TCMModel,
        loss_fn: TCMLoss,
        dataloader: DataLoader,
        checkpoint_id: str = "",
        benchmark_suite_id: str = "default",
        baseline_id: str = "",
        ablation_id: str = "",
    ) -> EvalResult:
        model.eval()
        model.to(self.device)

        total_losses = {}
        num_batches = 0
        failure_cases = []
        start_time = time.time()

        for batch_idx, batch in enumerate(dataloader):
            batch_dict = self._move_batch(batch)
            try:
                output = model(**batch_dict["model_inputs"])
                losses = loss_fn(output, **batch_dict["loss_targets"])
                for k, v in losses.items():
                    total_losses[k] = total_losses.get(k, 0.0) + (v.item() if isinstance(v, torch.Tensor) else v)

                # P2-2: 额外计算准确率指标, 反映真实记忆/理解能力
                extra = self._compute_p2_metrics(output, batch_dict["loss_targets"])
                for k, v in extra.items():
                    total_losses[k] = total_losses.get(k, 0.0) + v
            except Exception as e:
                failure_cases.append(f"batch_{batch_idx}: {str(e)[:200]}")
            num_batches += 1

        avg_metrics = {k: v / max(num_batches, 1) for k, v in total_losses.items()}
        elapsed = time.time() - start_time

        eval_id = f"er_{int(time.time())}"

        go_no_go = self._evaluate_go_no_go(avg_metrics)

        return EvalResult(
            evaluation_run_id=eval_id,
            model_checkpoint_id=checkpoint_id,
            baseline_id=baseline_id,
            ablation_id=ablation_id,
            benchmark_suite_id=benchmark_suite_id,
            metrics=avg_metrics,
            go_no_go_status=go_no_go,
            failure_cases=failure_cases,
            elapsed_seconds=elapsed,
        )

    def _compute_p2_metrics(self, output: dict, loss_targets: dict) -> Dict[str, float]:
        """P2-2 额外准确率指标 — 让 eval 报告反映真实理解/记忆能力而非弱 LM.

        返回可直接累加到 total_losses 字典的浮点指标。

        指标:
          multi_slot_acc      — 多 token 监督: 4 槽全部预测正确 (exact-match) 的比例
          multi_slot_slot0_acc — 槽 0 (event_type) 准确率 (对比基线用)
          retrieval_pos_sim   — 对比监督: 正样本对 activated_memory 余弦相似度均值
          retrieval_neg_sim   — 对比监督: 负样本对 activated_memory 余弦相似度均值
          retrieval_margin    — pos_sim - neg_sim (越大越好, 直观量化记忆对比效果)
        """
        metrics: Dict[str, float] = {}

        # ── 1. 多 token 槽准确率 ─────────────────────────────────────────────
        label_tokens = loss_targets.get("label_tokens")
        if label_tokens is not None and "multi_slot_logits" in output:
            ms_logits = output["multi_slot_logits"]   # [B, T_EVENT, vocab_size]
            # [B, T_EVENT] — 每槽 argmax
            preds = ms_logits.argmax(dim=-1)
            correct_per_slot = (preds == label_tokens).float()   # [B, T_EVENT]
            # exact-match: 全部 T_EVENT 槽都对
            exact = correct_per_slot.min(dim=-1).values          # [B]
            metrics["multi_slot_acc"] = exact.mean().item()
            # 槽 0 (event_type) 单独报告, 用于对比弱监督基线
            metrics["multi_slot_slot0_acc"] = correct_per_slot[:, 0].mean().item()

        # ── 2. 对比监督: 正负样本相似度差（P4-2: 改用 event_type_ids 判正负）─
        if label_tokens is not None and "activated_memory" in output:
            mem = output["activated_memory"]          # [B, memory_dim]
            B = mem.shape[0]
            if B >= 2:
                mem_norm = torch.nn.functional.normalize(mem, dim=-1)
                sim_mat = torch.mm(mem_norm, mem_norm.t())        # [B, B]

                # P4-2: 优先用 event_type_ids（枚举整数，稳定区分5类）判正负样本
                # 回退: 无 event_type_ids 时用 label_tokens[:,0]（BPE 首 token，可能趋同）
                et_ids = loss_targets.get("event_type_ids")
                if et_ids is not None and et_ids.dim() == 2:
                    # [B, S] → 末位 [B]
                    type_key = et_ids[:, -1]
                else:
                    # 回退旧行为
                    type_key = label_tokens[:, 0]

                same = (type_key.unsqueeze(0) == type_key.unsqueeze(1))  # [B, B]
                diag = torch.eye(B, device=mem.device, dtype=torch.bool)
                same_off = same & ~diag
                diff_off = ~same & ~diag

                if same_off.any():
                    pos_sim = sim_mat[same_off].mean().item()
                    metrics["retrieval_pos_sim"] = pos_sim
                if diff_off.any():
                    neg_sim = sim_mat[diff_off].mean().item()
                    metrics["retrieval_neg_sim"] = neg_sim
                if "retrieval_pos_sim" in metrics and "retrieval_neg_sim" in metrics:
                    metrics["retrieval_margin"] = (
                        metrics["retrieval_pos_sim"] - metrics["retrieval_neg_sim"]
                    )

        return metrics

    def _evaluate_go_no_go(self, metrics: Dict) -> GoNoGoStatus:
        criteria = self.auto_train_config.go_no_go_criteria
        if not criteria:
            return GoNoGoStatus.PENDING

        all_pass = True
        any_pass = False

        for criterion in criteria:
            value = metrics.get(criterion.metric_name, None)
            if value is None:
                all_pass = False
                continue

            passed = self._check_criterion(value, criterion)
            if passed:
                any_pass = True
            else:
                all_pass = False

        if all_pass:
            return GoNoGoStatus.GO
        if any_pass:
            return GoNoGoStatus.CONDITIONAL
        return GoNoGoStatus.NO_GO

    def _check_criterion(self, value: float, criterion: GoNoGoCriterion) -> bool:
        if criterion.comparison == "gte":
            return value >= criterion.threshold
        if criterion.comparison == "lte":
            return value <= criterion.threshold
        if criterion.comparison == "gt":
            return value > criterion.threshold
        if criterion.comparison == "lt":
            return value < criterion.threshold
        if criterion.comparison == "eq":
            return abs(value - criterion.threshold) < 1e-6
        return False

    def run_ablation(
        self,
        model: TCMModel,
        loss_fn: TCMLoss,
        dataloader: DataLoader,
        ablation_configs: List[AblationConfig],
        checkpoint_id: str = "",
        baseline_id: str = "same_scale_decoder",
    ) -> Dict[str, EvalResult]:
        results = {}

        baseline_result = self.evaluate(
            model,
            loss_fn,
            dataloader,
            checkpoint_id,
            baseline_id=baseline_id,
        )
        results["baseline"] = baseline_result

        for ablation in ablation_configs:
            ablated_model = self._create_ablated_model(model, ablation)
            ablation_result = self.evaluate(
                ablated_model,
                loss_fn,
                dataloader,
                checkpoint_id,
                baseline_id=baseline_id,
                ablation_id=ablation.name,
            )
            results[ablation.name] = ablation_result

        return results

    def _create_ablated_model(self, model: TCMModel, ablation: AblationConfig) -> TCMModel:
        import copy
        ablated = copy.deepcopy(model)

        if ablation.disable_memory and hasattr(ablated, "memory_field"):
            def disabled_memory(memory_self, state, temporal_context=None):
                batch_size = state.shape[0]
                memory = torch.zeros(batch_size, memory_self.memory_dim, device=state.device, dtype=state.dtype)
                return {"activated_memory": memory, "attention_weights": {}}

            ablated.memory_field.forward = types.MethodType(disabled_memory, ablated.memory_field)

        if ablation.disable_prediction and hasattr(ablated, "prediction_generator"):
            def disabled_prediction(pred_self, state, activated_memory, current_time=None):
                batch_size = state.shape[0]
                device = state.device
                dtype = state.dtype
                pred = torch.zeros(batch_size, pred_self.config.prediction_dim, device=device, dtype=dtype)
                event_predictions = [
                    {
                        "prediction": pred.clone(),
                        "confidence": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                        "falsifier_prob": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    }
                    for _ in pred_self.config.prediction_horizon_steps
                ]
                state_predictions = [
                    {
                        "prediction": torch.zeros_like(state),
                        "confidence": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                        "falsifier_prob": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    }
                    for _ in pred_self.config.prediction_horizon_steps
                ]
                return {
                    "event_predictions": event_predictions,
                    "state_predictions": state_predictions,
                    "coding_predictions": [],
                    "test_outcome": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    "error_location": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    "risk_prediction": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    "decay_prediction": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    "opportunity_prediction": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    "maintenance_risk": torch.zeros(batch_size, 1, device=device, dtype=dtype),
                    "prediction_repr": pred,
                }

            ablated.prediction_generator.forward = types.MethodType(disabled_prediction, ablated.prediction_generator)

        if ablation.disable_feedback and hasattr(ablated, "feedback_integrator"):
            def disabled_feedback(feedback_self, observed_state, predicted_state, attribution_context, time_distance, prev_state=None, feedback_source_ids=None):
                batch_size = observed_state.shape[0]
                device = observed_state.device
                dtype = observed_state.dtype
                return {
                    "error_repr": torch.zeros(batch_size, feedback_self.config.error_dim, device=device, dtype=dtype),
                    "error_type": torch.zeros(batch_size, feedback_self.config.num_error_categories, device=device, dtype=dtype),
                    "credit": torch.zeros(batch_size, feedback_self.config.attribution_dim, device=device, dtype=dtype),
                    "state_update": torch.zeros_like(observed_state),
                    "memory_update_signal": torch.zeros(batch_size, feedback_self.config.feedback_dim, device=device, dtype=dtype),
                    "update_gate": torch.zeros_like(observed_state) if prev_state is not None else None,
                }

            ablated.feedback_integrator.forward = types.MethodType(disabled_feedback, ablated.feedback_integrator)

        if ablation.disable_consolidation and hasattr(ablated, "consolidation_engine"):
            def disabled_consolidation(cons_self, state, episodic_memory, semantic_memory, **kwargs):
                return {
                    "consolidation_gate": torch.zeros(state.shape[0], 1, device=state.device, dtype=state.dtype),
                    "updates": {},
                }

            ablated.consolidation_engine.forward = types.MethodType(disabled_consolidation, ablated.consolidation_engine)

        if ablation.disable_credit_assignment and not ablation.disable_feedback and hasattr(ablated, "feedback_integrator"):
            original_feedback = ablated.feedback_integrator.forward

            def no_credit(feedback_self, *args, **kwargs):
                result = original_feedback(*args, **kwargs)
                if "credit" in result:
                    result["credit"] = torch.zeros_like(result["credit"])
                return result

            ablated.feedback_integrator.forward = types.MethodType(no_credit, ablated.feedback_integrator)

        if ablation.disable_temporal_dynamics and hasattr(ablated, "temporal_dynamics"):
            def disabled_temporal(dynamics_self, x, hidden_state=None, dt=None):
                # 真实 TemporalDynamicsUnit.forward 对序列取最后一步后经 output_proj 投影，
                # 返回 (B, event_dim) 2D 张量。disabled 版必须保持同样维度，
                # 否则下游 state_constructor.event_to_state(Linear) 收到 3D 张量抛形状异常，
                # 被 evaluator try/except 吞掉，导致 no_temporal 所有 batch loss 未累加 → total=0。
                # 恒等语义：跳过 temporal 变换，直接透传最后一个时间步作为 temporal_repr。
                if x.dim() == 3:
                    output = x[:, -1, :]   # (B, SEQ, D) → (B, D)
                else:
                    output = x             # 已是 (B, D)，原样透传
                return {"output": output, "hidden_state": hidden_state}

            ablated.temporal_dynamics.forward = types.MethodType(disabled_temporal, ablated.temporal_dynamics)

        return ablated

    def compare_with_baseline(
        self,
        tcm_result: EvalResult,
        baseline_result: EvalResult,
    ) -> Dict:
        comparison = {}
        for metric_name in tcm_result.metrics:
            tcm_val = tcm_result.metrics.get(metric_name, 0.0)
            base_val = baseline_result.metrics.get(metric_name, 0.0)
            delta = tcm_val - base_val
            relative = delta / max(abs(base_val), 1e-8)
            comparison[metric_name] = {
                "tcm": tcm_val,
                "baseline": base_val,
                "delta": delta,
                "relative_change": relative,
                "tcm_better": delta < 0 if "loss" in metric_name.lower() else delta > 0,
            }
        return comparison

    def _move_batch(self, batch) -> dict:
        model_inputs = {}
        for key in (
            "input_ids", "wall_clock", "relative_time", "duration",
            "periodicity", "uncertainty", "value_signal", "event_type_ids",
            "goal", "constraint_mask", "observed_state",
            "attribution_context", "time_distance", "feedback_source_ids",
        ):
            val = getattr(batch, key, None) if hasattr(batch, key) else None
            if val is None:
                val = batch.get(key, None) if isinstance(batch, dict) else None
            if val is not None and isinstance(val, torch.Tensor):
                model_inputs[key] = val.to(self.device)

        loss_targets = {}
        for key in (
            "labels",
            "target_event",
            "target_state",
            "test_outcome_label",
            "error_location_label",
            "target_memory",
            "memory_relevance",
            "order_labels",
            "actual_causality",
            "actual_correctness",
            "action_label",
            "advantage",
            "quality_label",
            "reference_state",
            "behavior_mask",
            "maintenance_risk_label",
            # P2-2 新增监督标签
            "label_tokens",    # [B, 4] next-event 前 4 个 BPE token
            "value_signal",    # [B, S] 价值信号 (兼 model_input 和 loss_target)
            # P4-2 新增: event_type_ids 用于 retrieval 正样本判定
            "event_type_ids",  # [B, S] — 同时是 model_input，这里双取供 loss/eval 使用
        ):
            val = getattr(batch, key, None) if hasattr(batch, key) else None
            if val is None:
                val = batch.get(key, None) if isinstance(batch, dict) else None
            if val is not None and isinstance(val, torch.Tensor):
                loss_targets[key] = val.to(self.device)

        # value_signal 同时是 model_input, 双侧传入
        if "value_signal" in loss_targets:
            model_inputs["value_signal"] = loss_targets["value_signal"]

        return {"model_inputs": model_inputs, "loss_targets": loss_targets}

    def build_comparison_report(self, results: Dict[str, EvalResult]) -> Dict:
        baseline = results.get("baseline")
        report = {"baseline_id": baseline.baseline_id if baseline else "", "runs": {}}
        for name, result in results.items():
            entry = {
                "evaluation_run_id": result.evaluation_run_id,
                "model_checkpoint_id": result.model_checkpoint_id,
                "baseline_id": result.baseline_id,
                "ablation_id": result.ablation_id,
                "benchmark_suite_id": result.benchmark_suite_id,
                "metrics": result.metrics,
                "go_no_go_status": result.go_no_go_status.value,
                "failure_cases": result.failure_cases,
            }
            if baseline is not None and name != "baseline":
                entry["comparison_to_baseline"] = self.compare_with_baseline(result, baseline)
            report["runs"][name] = entry
        return report

    def export_eval_report(self, result: EvalResult, output_dir: str) -> str:
        os.makedirs(output_dir, exist_ok=True)
        report = {
            "evaluation_run_id": result.evaluation_run_id,
            "model_checkpoint_id": result.model_checkpoint_id,
            "baseline_id": result.baseline_id,
            "ablation_id": result.ablation_id,
            "benchmark_suite_id": result.benchmark_suite_id,
            "metrics": result.metrics,
            "go_no_go_status": result.go_no_go_status.value,
            "failure_cases_count": len(result.failure_cases),
            "ablation_results": {
                k: {"metrics": v.metrics, "go_no_go": v.go_no_go_status.value}
                for k, v in result.ablation_results.items()
            },
            "elapsed_seconds": result.elapsed_seconds,
        }
        path = os.path.join(output_dir, f"eval_{result.evaluation_run_id}.json")
        with open(path, "w") as f:
            json.dump(report, f, indent=2)
        return path
