import os
import json
import time
import logging
from dataclasses import dataclass, field
from typing import Optional, List, Dict

import torch
from torch.optim import AdamW
from torch.optim.lr_scheduler import CosineAnnealingLR

from ..config import (
    TCMConfig, AutoTrainConfig, GoNoGoStatus, TrainingPhase, default_tcm_path,
)
from ..model.tcm_model import TCMModel
from .losses import TCMLoss
from .data import (
    CodeEvent, CodeEventDataProcessor, DataGovernor, EpisodeAssembler,
    TrainingManifest, TrainingEpisode, TCMBatch,
)
from .sandbox import SandboxRunner, PatchEvaluator
from .evaluator import TCMEvaluator, AblationConfig, EvalResult
from .trainer import TCMTrainer

logger = logging.getLogger("tcm.pipeline")


@dataclass
class PipelineState:
    phase: TrainingPhase
    step: int = 0
    epoch: int = 0
    best_metric: float = float("inf")
    best_checkpoint: str = ""
    patience_counter: int = 0
    go_no_go_history: List[Dict] = field(default_factory=list)
    training_manifest: Optional[TrainingManifest] = None
    status: str = "initialized"


class AutoTrainPipeline:
    def __init__(
        self,
        config: TCMConfig,
        output_dir: str = "",
        device: str = "cuda" if torch.cuda.is_available() else "cpu",
    ):
        self.config = config
        self.auto_config = config.auto_train
        self.output_dir = output_dir or default_tcm_path("runs", "auto_train")
        self.device = device

        self.model = TCMModel(config)
        self.loss_fn = TCMLoss(
            config.loss_weights,
            state_dim=config.state_constructor.state_dim,
            prediction_dim=config.prediction.prediction_dim,
            memory_dim=config.memory_field.memory_dim,
            attribution_dim=config.feedback.attribution_dim,
            vocab_size=config.vocab_size,
        )

        self.optimizer = AdamW(
            self.model.parameters(),
            lr=1e-4,
            weight_decay=0.01,
        )
        self.scheduler = CosineAnnealingLR(
            self.optimizer,
            T_max=100000,
        )

        self.trainer = TCMTrainer(
            config=config,
            model=self.model,
            loss_fn=self.loss_fn,
            optimizer=self.optimizer,
            scheduler=self.scheduler,
            device=device,
            output_dir=os.path.join(self.output_dir, "checkpoints"),
        )

        self.evaluator = TCMEvaluator(
            config=config,
            auto_train_config=self.auto_config,
            device=device,
        )

        self.data_governor = DataGovernor(self.auto_config.data_governance)
        self.episode_assembler = EpisodeAssembler(self.data_governor)
        self.manifest = TrainingManifest()

        if self.auto_config.sandbox.enabled:
            self.sandbox = SandboxRunner(self.auto_config.sandbox)
            self.patch_evaluator = PatchEvaluator(self.sandbox)
        else:
            self.sandbox = None
            self.patch_evaluator = None

        self.state = PipelineState(phase=self.auto_config.phase)

        os.makedirs(self.output_dir, exist_ok=True)
        os.makedirs(os.path.join(self.output_dir, "checkpoints"), exist_ok=True)
        os.makedirs(os.path.join(self.output_dir, "eval_reports"), exist_ok=True)
        os.makedirs(os.path.join(self.output_dir, "manifests"), exist_ok=True)

    def run(
        self,
        train_dataloader: torch.utils.data.DataLoader,
        eval_dataloader: Optional[torch.utils.data.DataLoader] = None,
        num_epochs: int = 1,
        ablation_configs: Optional[List[AblationConfig]] = None,
    ) -> PipelineState:
        self.state.status = "running"
        logger.info(f"AutoTrainPipeline starting phase={self.state.phase.value}")

        if eval_dataloader is None:
            eval_dataloader = train_dataloader

        for epoch in range(num_epochs):
            self.state.epoch = epoch
            logger.info(f"=== Epoch {epoch}/{num_epochs} ===")

            epoch_losses = self.trainer.train_epoch(train_dataloader, epoch)
            logger.info(f"Epoch {epoch} loss: {epoch_losses.get('total', 0):.4f}")

            if self.auto_config.auto_eval_after_epoch:
                eval_result = self.evaluator.evaluate(
                    model=self.model,
                    loss_fn=self.loss_fn,
                    dataloader=eval_dataloader,
                    checkpoint_id=f"epoch_{epoch}",
                )

                self._process_eval_result(eval_result, epoch)

                if ablation_configs and epoch == num_epochs - 1:
                    ablation_results = self.evaluator.run_ablation(
                        model=self.model,
                        loss_fn=self.loss_fn,
                        dataloader=eval_dataloader,
                        ablation_configs=ablation_configs,
                        checkpoint_id=f"epoch_{epoch}",
                    )
                    self._process_ablation_results(ablation_results, epoch)

                should_stop = self._check_early_stopping(eval_result)
                if should_stop:
                    logger.info("Early stopping triggered")
                    break

                if eval_result.go_no_go_status == GoNoGoStatus.NO_GO:
                    if self.auto_config.rollback_on_no_go and self.state.best_checkpoint:
                        logger.info("No-go detected, rolling back to best checkpoint")
                        self.trainer.load_checkpoint(self.state.best_checkpoint)
                    if self.auto_config.max_retries_on_failure > 0:
                        self.state.patience_counter += 1
                        if self.state.patience_counter >= self.auto_config.max_retries_on_failure:
                            logger.info("Max retries reached, stopping pipeline")
                            break

        self._export_manifest()
        self.state.status = "completed"
        logger.info(f"AutoTrainPipeline completed. Best metric: {self.state.best_metric:.4f}")
        return self.state

    def run_sandbox_evaluation(
        self,
        source_dir: str,
        patch_content: str,
        episode_id: str,
        test_path: str = "",
        benchmark_cmd: str = "",
    ) -> Dict:
        if self.patch_evaluator is None:
            return {"error": "Sandbox not enabled"}

        results = self.patch_evaluator.evaluate_patch(
            source_dir=source_dir,
            patch_content=patch_content,
            test_path=test_path,
            benchmark_cmd=benchmark_cmd,
        )

        feedback_signals = self.patch_evaluator.results_to_feedback(
            results, episode_id=episode_id,
        )
        execution_traces = self.patch_evaluator.results_to_execution_traces(
            results, episode_id=episode_id,
        )

        return {
            "sandbox_results": {k: {"passed": v.passed, "exit_code": v.exit_code} for k, v in results.items() if v is not None},
            "feedback_signals": len(feedback_signals),
            "execution_traces": len(execution_traces),
        }

    def assemble_and_validate_episode(
        self,
        events: List[CodeEvent],
        episode_id: str,
        repo_ref: str,
        task_source: str,
        outcome: str = "",
        license_class: str = "",
    ) -> Optional[TrainingEpisode]:
        self.episode_assembler.start_episode(
            episode_id=episode_id,
            repo_ref=repo_ref,
            task_source=task_source,
            license_class=license_class,
        )

        for event in events:
            self.episode_assembler.append_event(episode_id, event)

        episode = self.episode_assembler.finalize_episode(
            episode_id=episode_id,
            outcome=outcome,
        )

        if episode is not None:
            self.manifest.add_episode(episode)

        return episode

    def _process_eval_result(self, eval_result: EvalResult, epoch: int) -> None:
        report_path = self.evaluator.export_eval_report(
            eval_result,
            os.path.join(self.output_dir, "eval_reports"),
        )
        logger.info(f"Eval report: {report_path}")

        self.state.go_no_go_history.append({
            "epoch": epoch,
            "status": eval_result.go_no_go_status.value,
            "total_loss": eval_result.metrics.get("total", float("inf")),
        })

        current_metric = eval_result.metrics.get(
            self.auto_config.early_stopping_metric, float("inf")
        )

        if current_metric < self.state.best_metric - self.auto_config.early_stopping_delta:
            self.state.best_metric = current_metric
            self.state.patience_counter = 0
            if self.auto_config.checkpoint_on_go:
                best_path = self.trainer.save_checkpoint("best")
                self.state.best_checkpoint = best_path
        else:
            self.state.patience_counter += 1

    def _process_ablation_results(self, results: Dict[str, EvalResult], epoch: int) -> None:
        baseline = results.get("baseline")
        if baseline is None:
            return

        for name, result in results.items():
            if name == "baseline":
                continue
            comparison = self.evaluator.compare_with_baseline(result, baseline)
            report = {
                "epoch": epoch,
                "ablation": name,
                "comparison": comparison,
            }
            path = os.path.join(self.output_dir, "eval_reports", f"ablation_{name}_epoch_{epoch}.json")
            with open(path, "w") as f:
                json.dump(report, f, indent=2, default=str)
            logger.info(f"Ablation '{name}' report saved: {path}")

    def _check_early_stopping(self, eval_result: EvalResult) -> bool:
        if self.auto_config.early_stopping_patience <= 0:
            return False
        return self.state.patience_counter >= self.auto_config.early_stopping_patience

    def _export_manifest(self) -> None:
        if not self.auto_config.export_training_manifest:
            return

        manifest_dict = self.manifest.to_dict()
        manifest_dict["pipeline_state"] = {
            "phase": self.state.phase.value,
            "epoch": self.state.epoch,
            "best_metric": self.state.best_metric,
            "go_no_go_history": self.state.go_no_go_history,
            "status": self.state.status,
        }

        path = os.path.join(
            self.output_dir, "manifests", f"manifest_{int(time.time())}.json"
        )
        with open(path, "w") as f:
            json.dump(manifest_dict, f, indent=2, default=str)
        logger.info(f"Training manifest exported: {path}")

    def get_pipeline_summary(self) -> Dict:
        return {
            "phase": self.state.phase.value,
            "epoch": self.state.epoch,
            "step": self.trainer.global_step,
            "best_metric": self.state.best_metric,
            "best_checkpoint": self.state.best_checkpoint,
            "patience_counter": self.state.patience_counter,
            "go_no_go_decisions": len(self.state.go_no_go_history),
            "manifest_episodes": len(self.manifest.episodes),
            "data_governor_stats": self.data_governor.get_stats(),
            "status": self.state.status,
        }
