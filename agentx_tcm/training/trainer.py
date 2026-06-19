import os
import time
import torch
from torch import nn
from torch.optim import Optimizer
from torch.utils.data import DataLoader
from torch.cuda.amp import GradScaler, autocast

from ..config import TCMConfig, default_tcm_path
from ..model.tcm_model import TCMModel
from .losses import TCMLoss
from .data import CodeEventDataProcessor, TCMBatch


class TCMTrainer:
    def __init__(
        self,
        config: TCMConfig,
        model: TCMModel,
        loss_fn: TCMLoss,
        optimizer: Optimizer,
        scheduler=None,
        device: str = "cuda",
        output_dir: str = "",
        gradient_accumulation_steps: int = 1,
        max_grad_norm: float = 1.0,
        use_amp: bool = True,
        log_interval: int = 10,
        save_interval: int = 1000,
    ):
        self.config = config
        self.model = model
        self.loss_fn = loss_fn
        self.optimizer = optimizer
        self.scheduler = scheduler
        self.device = device
        self.output_dir = output_dir or default_tcm_path("checkpoints")
        self.gradient_accumulation_steps = gradient_accumulation_steps
        self.max_grad_norm = max_grad_norm
        self.use_amp = use_amp
        self.log_interval = log_interval
        self.save_interval = save_interval

        self.scaler = GradScaler() if use_amp else None
        self.global_step = 0
        self.accumulation_count = 0

        os.makedirs(self.output_dir, exist_ok=True)

    def _to_device(self, value):
        return value.to(self.device) if value is not None and hasattr(value, "to") else value

    def _move_batch_to_device(self, batch: TCMBatch) -> dict:
        model_inputs = {
            "input_ids": batch.input_ids.to(self.device),
            "wall_clock": batch.wall_clock.to(self.device),
            "relative_time": batch.relative_time.to(self.device),
            "duration": batch.duration.to(self.device),
            "periodicity": batch.periodicity.to(self.device),
            "uncertainty": batch.uncertainty.to(self.device),
            "value_signal": batch.value_signal.to(self.device),
            "event_type_ids": batch.event_type_ids.to(self.device) if batch.event_type_ids is not None else None,
            "goal": batch.goal.to(self.device) if batch.goal is not None else None,
            "constraint_mask": batch.constraint_mask.to(self.device) if batch.constraint_mask is not None else None,
            "observed_state": batch.observed_state.to(self.device) if batch.observed_state is not None else None,
            "attribution_context": batch.attribution_context.to(self.device) if batch.attribution_context is not None else None,
            "time_distance": batch.time_distance.to(self.device) if batch.time_distance is not None else None,
            "feedback_source_ids": batch.feedback_source_ids.to(self.device) if batch.feedback_source_ids is not None else None,
        }
        loss_targets = {
            "labels": self._to_device(batch.labels),
            "target_event": self._to_device(batch.target_event),
            "target_state": self._to_device(batch.target_state),
            "test_outcome_label": self._to_device(batch.test_outcome_label),
            "error_location_label": self._to_device(batch.error_location_label),
            "target_memory": self._to_device(batch.target_memory),
            "memory_relevance": self._to_device(batch.memory_relevance),
            "order_labels": self._to_device(batch.order_labels),
            "actual_causality": self._to_device(batch.actual_causality),
            "actual_correctness": self._to_device(batch.actual_correctness),
            "action_label": self._to_device(batch.action_label),
            "advantage": self._to_device(batch.advantage),
            "quality_label": self._to_device(batch.quality_label),
            "reference_state": self._to_device(batch.reference_state),
            "behavior_mask": self._to_device(batch.behavior_mask),
            "maintenance_risk_label": self._to_device(batch.maintenance_risk_label),
        }
        return {
            "model_inputs": {k: v for k, v in model_inputs.items() if v is not None},
            "loss_targets": {k: v for k, v in loss_targets.items() if v is not None},
        }

    def _train_step(self, batch: dict) -> dict:
        self.model.train()
        model_inputs = batch.get("model_inputs", batch)
        loss_targets = batch.get("loss_targets", {})

        if self.use_amp:
            with autocast():
                output = self.model(**model_inputs)
                losses = self.loss_fn(output, **loss_targets)
                loss = losses["total"] / self.gradient_accumulation_steps
        else:
            output = self.model(**model_inputs)
            losses = self.loss_fn(output, **loss_targets)
            loss = losses["total"] / self.gradient_accumulation_steps

        if self.use_amp:
            self.scaler.scale(loss).backward()
        else:
            loss.backward()

        self.accumulation_count += 1

        if self.accumulation_count >= self.gradient_accumulation_steps:
            if self.use_amp:
                self.scaler.unscale_(self.optimizer)
                nn.utils.clip_grad_norm_(self.model.parameters(), self.max_grad_norm)
                self.scaler.step(self.optimizer)
                self.scaler.update()
            else:
                nn.utils.clip_grad_norm_(self.model.parameters(), self.max_grad_norm)
                self.optimizer.step()

            if self.scheduler is not None:
                self.scheduler.step()

            self.optimizer.zero_grad()
            self.accumulation_count = 0
            self.global_step += 1

        return {k: v.item() if isinstance(v, torch.Tensor) else v for k, v in losses.items()}

    def train_epoch(self, dataloader: DataLoader, epoch: int) -> dict:
        total_losses = {}
        num_batches = 0
        start_time = time.time()

        for batch_idx, batch in enumerate(dataloader):
            batch_dict = self._move_batch_to_device(batch)
            step_losses = self._train_step(batch_dict)

            for k, v in step_losses.items():
                total_losses[k] = total_losses.get(k, 0.0) + v
            num_batches += 1

            if batch_idx % self.log_interval == 0:
                avg_losses = {k: v / num_batches for k, v in total_losses.items()}
                elapsed = time.time() - start_time
                print(
                    f"Epoch {epoch} | Step {self.global_step} | "
                    f"Batch {batch_idx}/{len(dataloader)} | "
                    f"Loss: {avg_losses.get('total', 0):.4f} | "
                    f"Time: {elapsed:.1f}s"
                )

            if self.global_step > 0 and self.global_step % self.save_interval == 0:
                self.save_checkpoint(f"step_{self.global_step}")

        avg_losses = {k: v / max(num_batches, 1) for k, v in total_losses.items()}
        avg_losses["epoch"] = epoch
        avg_losses["elapsed"] = time.time() - start_time
        return avg_losses

    def train(self, dataloader: DataLoader, num_epochs: int) -> list:
        all_epoch_losses = []
        for epoch in range(num_epochs):
            epoch_losses = self.train_epoch(dataloader, epoch)
            all_epoch_losses.append(epoch_losses)
            print(f"Epoch {epoch} completed. Total loss: {epoch_losses.get('total', 0):.4f}")
            self.save_checkpoint(f"epoch_{epoch}")
        return all_epoch_losses

    @torch.no_grad()
    def evaluate(self, dataloader: DataLoader) -> dict:
        self.model.eval()
        total_losses = {}
        num_batches = 0

        for batch in dataloader:
            batch_dict = self._move_batch_to_device(batch)
            output = self.model(**batch_dict["model_inputs"])
            losses = self.loss_fn(output, **batch_dict["loss_targets"])

            for k, v in losses.items():
                total_losses[k] = total_losses.get(k, 0.0) + (v.item() if isinstance(v, torch.Tensor) else v)
            num_batches += 1

        return {k: v / max(num_batches, 1) for k, v in total_losses.items()}

    def save_checkpoint(self, name: str, extra: dict = None) -> str:
        path = os.path.join(self.output_dir, f"tcm_{name}.pt")
        checkpoint = {
            "model_state_dict": self.model.state_dict(),
            "optimizer_state_dict": self.optimizer.state_dict(),
            "global_step": self.global_step,
            "config": self.config.to_dict(),
            "timestamp": time.time(),
        }
        if self.scheduler is not None:
            checkpoint["scheduler_state_dict"] = self.scheduler.state_dict()
        if extra is not None:
            checkpoint["extra"] = extra
        torch.save(checkpoint, path)
        print(f"Checkpoint saved: {path}")
        return path

    def load_checkpoint(self, path: str) -> None:
        checkpoint = torch.load(path, map_location=self.device)
        self.model.load_state_dict(checkpoint["model_state_dict"])
        self.optimizer.load_state_dict(checkpoint["optimizer_state_dict"])
        self.global_step = checkpoint.get("global_step", 0)
        if self.scheduler is not None and "scheduler_state_dict" in checkpoint:
            self.scheduler.load_state_dict(checkpoint["scheduler_state_dict"])
        print(f"Checkpoint loaded: {path}, step={self.global_step}")
