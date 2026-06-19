from __future__ import annotations

import hashlib
import json
import time as time_mod
from abc import ABC, abstractmethod
from dataclasses import asdict, dataclass, field, is_dataclass
from enum import Enum
from typing import Any, Dict, List, Optional

try:
    import torch
    from torch.utils.data import Dataset, DataLoader
except ImportError:
    torch = None
    Dataset = object
    DataLoader = object

from ..config import (
    ActionType,
    CodeEventType,
    DataGovernanceConfig,
    ErrorCategory,
    FeedbackSourceType,
    MemoryType,
    PredictionHorizon,
    PredictionType,
)


SCHEMA_VERSION = "tcm.phase2.v1"


def stable_hash(payload: Any) -> str:
    encoded = json.dumps(_to_plain(payload), sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def stable_id(prefix: str, *parts: Any, length: int = 16) -> str:
    return f"{prefix}_{stable_hash(parts)[:length]}"


def _to_plain(value: Any) -> Any:
    if isinstance(value, Enum):
        return value.value
    if is_dataclass(value):
        return _to_plain(asdict(value))
    if isinstance(value, dict):
        return {str(k): _to_plain(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_to_plain(v) for v in value]
    return value


@dataclass
class SourceRecord:
    source_id: str
    source_type: str
    uri: str = ""
    license_class: str = ""
    collected_at: float = 0.0
    content_hash: str = ""
    metadata: Dict[str, Any] = field(default_factory=dict)

    def __post_init__(self) -> None:
        if not self.content_hash:
            self.content_hash = stable_hash(
                {
                    "source_id": self.source_id,
                    "source_type": self.source_type,
                    "uri": self.uri,
                    "license_class": self.license_class,
                    "metadata": self.metadata,
                }
            )


@dataclass
class TaskSpec:
    task_id: str
    goal_text: str
    constraints: str = ""
    source_ref: str = ""
    difficulty: str = ""
    labels: Dict[str, Any] = field(default_factory=dict)


@dataclass
class TeacherRequest:
    episode_id: str
    prompt: str
    context: Dict[str, Any] = field(default_factory=dict)
    target_capability: str = "coding"


@dataclass
class TeacherResponse:
    teacher_run_id: str
    provider_name: str
    model_name: str
    episode_id: str
    prompt_hash: str
    response_text: str
    response_hash: str
    confidence: float = 0.5
    rationale: str = ""
    latency_ms: float = 0.0
    generated_at: float = 0.0
    metadata: Dict[str, Any] = field(default_factory=dict)


@dataclass
class TeacherRun:
    teacher_run_id: str
    provider_name: str
    model_name: str
    prompt_hash: str
    response_hash: str
    latency_ms: float = 0.0
    generated_at: float = 0.0
    raw_response_ref: str = ""
    quality_score: float = 0.0
    metadata: Dict[str, Any] = field(default_factory=dict)


@dataclass
class CandidateAction:
    candidate_action_id: str
    episode_id: str
    action_type: str
    content_ref: str
    source_teacher_run_id: str = ""
    confidence: float = 0.0
    rationale: str = ""
    rank: int = 0
    metadata: Dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_teacher_response(
        cls,
        response: TeacherResponse,
        action_type: str = ActionType.EDIT.value,
        rank: int = 0,
    ) -> "CandidateAction":
        return cls(
            candidate_action_id=stable_id(
                "ca",
                response.teacher_run_id,
                response.episode_id,
                response.response_hash,
                rank,
            ),
            episode_id=response.episode_id,
            action_type=action_type,
            content_ref=response.response_text,
            source_teacher_run_id=response.teacher_run_id,
            confidence=response.confidence,
            rationale=response.rationale,
            rank=rank,
            metadata={"provider_name": response.provider_name, "model_name": response.model_name},
        )


@dataclass
class ExecutionFeedback:
    feedback_id: str
    source_type: str
    source_ref: str
    observed_value: str
    passed: Optional[bool] = None
    exit_code: Optional[int] = None
    duration_ms: float = 0.0
    reliability: float = 1.0
    delay_steps: int = 0
    metadata: Dict[str, Any] = field(default_factory=dict)


@dataclass
class EpisodeLabels:
    target_event_ref: str = ""
    target_state_ref: str = ""
    test_outcome_label: Optional[float] = None
    error_location_label: Optional[float] = None
    memory_relevance_label: Optional[float] = None
    temporal_order_label: Optional[int] = None
    credit_assignment_label: Optional[float] = None
    uncertainty_correctness_label: Optional[float] = None
    action_label: Optional[int] = None
    consolidation_quality_label: Optional[float] = None
    behavior_preservation_label: Optional[float] = None
    maintenance_risk_label: Optional[float] = None


@dataclass
class EpisodeQuality:
    label_reliability: float = 0.0
    reproducibility_score: float = 0.0
    contamination_risk: float = 0.0
    license_risk: float = 0.0
    teacher_agreement: float = 0.0
    notes: str = ""


class TeacherProvider(ABC):
    provider_name: str
    model_name: str

    @abstractmethod
    def generate(self, request: TeacherRequest) -> TeacherResponse:
        raise NotImplementedError


class MockTeacherProvider(TeacherProvider):
    def __init__(self, provider_name: str = "mock", model_name: str = "mock-teacher-v1"):
        self.provider_name = provider_name
        self.model_name = model_name

    def generate(self, request: TeacherRequest) -> TeacherResponse:
        start = time_mod.monotonic()
        response_text = (
            f"[{self.provider_name}] action=edit; capability={request.target_capability}; "
            f"episode={request.episode_id}; prompt_hash={stable_hash(request.prompt)[:12]}"
        )
        latency_ms = (time_mod.monotonic() - start) * 1000.0
        return TeacherResponse(
            teacher_run_id=stable_id(
                "tr",
                self.provider_name,
                self.model_name,
                request.episode_id,
                request.prompt,
                request.context,
            ),
            provider_name=self.provider_name,
            model_name=self.model_name,
            episode_id=request.episode_id,
            prompt_hash=stable_hash({"prompt": request.prompt, "context": request.context}),
            response_text=response_text,
            response_hash=stable_hash(response_text),
            confidence=0.5,
            rationale="mock teacher response for deterministic Phase 2 data plumbing",
            latency_ms=latency_ms,
            generated_at=0.0,
            metadata={"mock": True},
        )


class TeacherRecorder:
    def record(self, response: TeacherResponse, quality_score: float = 0.0) -> TeacherRun:
        return TeacherRun(
            teacher_run_id=response.teacher_run_id,
            provider_name=response.provider_name,
            model_name=response.model_name,
            prompt_hash=response.prompt_hash,
            response_hash=response.response_hash,
            latency_ms=response.latency_ms,
            generated_at=response.generated_at,
            raw_response_ref=response.response_text,
            quality_score=quality_score,
            metadata=response.metadata,
        )


@dataclass
class CodeEvent:
    code_event_id: str
    episode_id: str
    event_type: CodeEventType
    occurred_at: float
    sequence_index: int
    actor: str
    target_ref: str
    content_ref: str
    state_before_ref: str = ""
    state_after_ref: str = ""
    uncertainty: float = 0.0
    value_signal: float = 0.0
    schema_version: str = SCHEMA_VERSION
    source_id: str = ""
    split: str = ""
    content_hash: str = ""
    metadata: Dict[str, Any] = field(default_factory=dict)

    def __post_init__(self) -> None:
        if not self.content_hash:
            self.content_hash = stable_hash(
                {
                    "episode_id": self.episode_id,
                    "event_type": self.event_type,
                    "sequence_index": self.sequence_index,
                    "actor": self.actor,
                    "target_ref": self.target_ref,
                    "content_ref": self.content_ref,
                    "state_before_ref": self.state_before_ref,
                    "state_after_ref": self.state_after_ref,
                }
            )
        if not self.code_event_id:
            self.code_event_id = stable_id("ce", self.episode_id, self.sequence_index, self.content_hash)

    def to_dict(self) -> Dict[str, Any]:
        return _to_plain(self)


@dataclass
class RepositoryState:
    repository_state_id: str
    repo_ref: str
    commit_ref: str
    file_tree_hash: str = ""
    dependency_hash: str = ""
    test_status: str = "unknown"
    lint_status: str = "unknown"
    build_status: str = "unknown"
    coverage_summary: str = ""
    runtime_summary: str = ""
    known_failures: str = ""


@dataclass
class TaskState:
    task_state_id: str
    episode_id: str
    goal_text: str
    constraints: str = ""
    current_hypothesis: str = ""
    open_questions: str = ""
    risk_level: float = 0.0
    time_pressure: float = 0.0
    confidence: float = 0.5
    blocked_reason: str = ""


@dataclass
class ExecutionTrace:
    execution_trace_id: str
    episode_id: str
    command: str
    exit_code: int = -1
    stdout_ref: str = ""
    stderr_ref: str = ""
    duration_ms: float = 0.0
    failure_signature: str = ""
    assertion_failures: str = ""
    performance_metrics: str = ""
    environment_ref: str = ""


@dataclass
class PredictionRecord:
    prediction_record_id: str
    episode_id: str
    made_at_event_id: str
    horizon: PredictionHorizon
    prediction_type: PredictionType
    predicted_value: str
    confidence: float = 0.5
    evidence_refs: str = ""
    expires_at_event_id: str = ""


@dataclass
class FeedbackSignal:
    feedback_signal_id: str
    episode_id: str
    source_type: FeedbackSourceType
    source_ref: str
    observed_value: str
    target_prediction_id: str = ""
    delay_steps: int = 0
    reliability: float = 1.0
    noise_notes: str = ""


@dataclass
class CreditAssignment:
    credit_assignment_id: str
    episode_id: str
    feedback_signal_id: str
    candidate_event_ids: str = ""
    attributed_event_ids: str = ""
    credit_scores: str = ""
    causal_explanation: str = ""
    confidence: float = 0.0


@dataclass
class MemoryRecord:
    memory_record_id: str
    memory_type: MemoryType
    source_episode_ids: str = ""
    content_ref: str = ""
    embedding_ref: str = ""
    validity_scope: str = ""
    decay_policy: str = "standard"
    last_used_at: float = 0.0
    quality_score: float = 0.0


@dataclass
class ConsolidationRecord:
    consolidation_record_id: str
    source_memory_ids: str = ""
    target_memory_type: MemoryType = MemoryType.SEMANTIC
    consolidation_reason: str = ""
    quality_label: float = 0.0
    expected_future_utility: float = 0.0
    ablation_required: bool = False


@dataclass
class TrainingEpisode:
    training_episode_id: str
    repo_ref: str
    task_source: str
    event_ids: str = ""
    initial_state_ref: str = ""
    final_state_ref: str = ""
    outcome: str = ""
    license_class: str = ""
    contamination_status: str = "unchecked"
    reproducibility_status: str = "unchecked"
    schema_version: str = SCHEMA_VERSION
    source: Optional[SourceRecord] = None
    task: Optional[TaskSpec] = None
    split: str = ""
    events: List[CodeEvent] = field(default_factory=list)
    teacher_runs: List[TeacherRun] = field(default_factory=list)
    candidate_actions: List[CandidateAction] = field(default_factory=list)
    execution_feedback: List[ExecutionFeedback] = field(default_factory=list)
    labels: EpisodeLabels = field(default_factory=EpisodeLabels)
    quality: EpisodeQuality = field(default_factory=EpisodeQuality)
    content_hash: str = ""
    metadata: Dict[str, Any] = field(default_factory=dict)

    def refresh(self) -> None:
        self.events.sort(key=lambda event: event.sequence_index)
        self.event_ids = ",".join(event.code_event_id for event in self.events)
        self.content_hash = stable_hash(self.to_dict(include_hash=False))

    def to_dict(self, include_hash: bool = True) -> Dict[str, Any]:
        payload = _to_plain(self)
        if not include_hash:
            payload.pop("content_hash", None)
        return payload


@dataclass
class EvaluationRun:
    evaluation_run_id: str
    model_checkpoint_id: str
    benchmark_suite_id: str
    baseline_refs: str = ""
    ablation_refs: str = ""
    metrics: str = ""
    failure_cases_ref: str = ""
    contamination_report_ref: str = ""


@dataclass
class ModelCheckpoint:
    model_checkpoint_id: str
    model_config_ref: str
    training_data_manifest_ref: str
    training_code_ref: str
    parameter_count: int = 0
    context_length: int = 8192
    mechanism_flags: str = ""
    created_at: float = 0.0


@dataclass
class TCMBatch:
    input_ids: torch.Tensor
    wall_clock: torch.Tensor
    relative_time: torch.Tensor
    duration: torch.Tensor
    periodicity: torch.Tensor
    uncertainty: torch.Tensor
    value_signal: torch.Tensor
    event_type_ids: torch.Tensor
    goal: Optional[torch.Tensor] = None
    constraint_mask: Optional[torch.Tensor] = None
    observed_state: Optional[torch.Tensor] = None
    attribution_context: Optional[torch.Tensor] = None
    time_distance: Optional[torch.Tensor] = None
    feedback_source_ids: Optional[torch.Tensor] = None
    error_category_ids: Optional[torch.Tensor] = None
    labels: Optional[torch.Tensor] = None
    target_event: Optional[torch.Tensor] = None
    target_state: Optional[torch.Tensor] = None
    test_outcome_label: Optional[torch.Tensor] = None
    error_location_label: Optional[torch.Tensor] = None
    target_memory: Optional[torch.Tensor] = None
    memory_relevance: Optional[torch.Tensor] = None
    order_labels: Optional[torch.Tensor] = None
    actual_correctness: Optional[torch.Tensor] = None
    actual_causality: Optional[torch.Tensor] = None
    action_label: Optional[torch.Tensor] = None
    advantage: Optional[torch.Tensor] = None
    quality_label: Optional[torch.Tensor] = None
    reference_state: Optional[torch.Tensor] = None
    behavior_mask: Optional[torch.Tensor] = None
    maintenance_risk_label: Optional[torch.Tensor] = None


_EVENT_TYPE_TO_ID = {et: i for i, et in enumerate(CodeEventType)}
_FEEDBACK_SOURCE_TO_ID = {fs: i for i, fs in enumerate(FeedbackSourceType)}
_ERROR_CATEGORY_TO_ID = {ec: i for i, ec in enumerate(ErrorCategory)}


class CodeEventDataset(Dataset):
    def __init__(
        self,
        events: List[CodeEvent],
        tokenizer=None,
        max_length: int = 512,
        state_dim: int = 1024,
    ):
        self.events = events
        self.tokenizer = tokenizer
        self.max_length = max_length
        self.state_dim = state_dim

    def __len__(self) -> int:
        return len(self.events)

    def __getitem__(self, idx: int) -> Dict[str, torch.Tensor]:
        if torch is None:
            raise RuntimeError("CodeEventDataset requires torch")

        event = self.events[idx]

        if self.tokenizer is not None:
            text = f"{event.actor} {event.event_type.value} {event.target_ref} {event.content_ref}"
            tokens = self.tokenizer(
                text,
                max_length=self.max_length,
                truncation=True,
                padding="max_length",
                return_tensors="pt",
            )
            input_ids = tokens["input_ids"].squeeze(0)
        else:
            input_ids = self._deterministic_input_ids(event)

        return {
            "input_ids": input_ids,
            "wall_clock": torch.tensor(event.occurred_at, dtype=torch.float32),
            "relative_time": torch.tensor(float(event.sequence_index), dtype=torch.float32),
            "duration": torch.tensor(1.0, dtype=torch.float32),
            "periodicity": torch.tensor(0.0, dtype=torch.float32),
            "uncertainty": torch.tensor(event.uncertainty, dtype=torch.float32),
            "value_signal": torch.tensor(event.value_signal, dtype=torch.float32),
            "event_type_ids": torch.tensor(_EVENT_TYPE_TO_ID.get(event.event_type, 0), dtype=torch.long),
        }

    def _deterministic_input_ids(self, event: CodeEvent) -> torch.Tensor:
        seed = stable_hash(
            {
                "event_id": event.code_event_id,
                "type": event.event_type,
                "target": event.target_ref,
                "content": event.content_ref,
            }
        ).encode("utf-8")
        values: List[int] = []
        counter = 0
        while len(values) < self.max_length:
            block = hashlib.sha256(seed + counter.to_bytes(8, "big")).digest()
            values.extend(int(byte) for byte in block)
            counter += 1
        vocab_floor = 128000
        return torch.tensor([value % vocab_floor for value in values[: self.max_length]], dtype=torch.long)


class CodeEventDataProcessor:
    def __init__(
        self,
        tokenizer=None,
        max_length: int = 512,
        state_dim: int = 1024,
        batch_size: int = 8,
        num_workers: int = 4,
    ):
        self.tokenizer = tokenizer
        self.max_length = max_length
        self.state_dim = state_dim
        self.batch_size = batch_size
        self.num_workers = num_workers

    def create_dataloader(self, events: List[CodeEvent], shuffle: bool = True) -> DataLoader:
        dataset = CodeEventDataset(
            events=events,
            tokenizer=self.tokenizer,
            max_length=self.max_length,
            state_dim=self.state_dim,
        )
        return DataLoader(
            dataset,
            batch_size=self.batch_size,
            shuffle=shuffle,
            num_workers=self.num_workers,
            pin_memory=True,
            collate_fn=self.collate_temporal_batch,
        )

    def collate_temporal_batch(self, batch: List[Dict]) -> TCMBatch:
        if torch is None:
            raise RuntimeError("collate_temporal_batch requires torch")

        required = {
            "input_ids": torch.stack([b["input_ids"] for b in batch]),
            "wall_clock": torch.stack([b["wall_clock"] for b in batch]),
            "relative_time": torch.stack([b["relative_time"] for b in batch]),
            "duration": torch.stack([b["duration"] for b in batch]),
            "periodicity": torch.stack([b["periodicity"] for b in batch]),
            "uncertainty": torch.stack([b["uncertainty"] for b in batch]),
            "value_signal": torch.stack([b["value_signal"] for b in batch]),
            "event_type_ids": torch.stack([b["event_type_ids"] for b in batch]),
        }
        optional = {}
        for key in (
            "goal",
            "constraint_mask",
            "observed_state",
            "attribution_context",
            "time_distance",
            "feedback_source_ids",
            "error_category_ids",
            "labels",
            "target_event",
            "target_state",
            "test_outcome_label",
            "error_location_label",
            "target_memory",
            "memory_relevance",
            "order_labels",
            "actual_correctness",
            "actual_causality",
            "action_label",
            "advantage",
            "quality_label",
            "reference_state",
            "behavior_mask",
            "maintenance_risk_label",
        ):
            values = [b.get(key) for b in batch]
            if all(value is not None for value in values):
                optional[key] = torch.stack(values)
        return TCMBatch(**required, **optional)

    @staticmethod
    def code_event_from_diff(
        diff_text: str,
        occurred_at: float,
        episode_id: str = "",
        actor: str = "developer",
        target_ref: str = "",
        sequence_index: int = 0,
        uncertainty: float = 0.0,
        value_signal: float = 0.0,
    ) -> CodeEvent:
        content_ref = diff_text[:500]
        return CodeEvent(
            code_event_id=stable_id("ce", "diff", episode_id, target_ref, sequence_index, content_ref),
            episode_id=episode_id,
            event_type=CodeEventType.DIFF,
            occurred_at=occurred_at,
            sequence_index=sequence_index,
            actor=actor,
            target_ref=target_ref,
            content_ref=content_ref,
            uncertainty=uncertainty,
            value_signal=value_signal,
        )

    @staticmethod
    def code_event_from_test(
        test_output: str,
        occurred_at: float,
        episode_id: str = "",
        target_ref: str = "",
        sequence_index: int = 0,
        value_signal: float = 0.0,
    ) -> CodeEvent:
        content_ref = test_output[:500]
        return CodeEvent(
            code_event_id=stable_id("ce", "test", episode_id, target_ref, sequence_index, content_ref),
            episode_id=episode_id,
            event_type=CodeEventType.TEST,
            occurred_at=occurred_at,
            sequence_index=sequence_index,
            actor="test_runner",
            target_ref=target_ref,
            content_ref=content_ref,
            uncertainty=0.0,
            value_signal=value_signal,
        )

    @staticmethod
    def code_event_from_compile(
        compile_output: str,
        occurred_at: float,
        episode_id: str = "",
        target_ref: str = "",
        sequence_index: int = 0,
    ) -> CodeEvent:
        content_ref = compile_output[:500]
        return CodeEvent(
            code_event_id=stable_id("ce", "compile", episode_id, target_ref, sequence_index, content_ref),
            episode_id=episode_id,
            event_type=CodeEventType.COMPILE,
            occurred_at=occurred_at,
            sequence_index=sequence_index,
            actor="compiler",
            target_ref=target_ref,
            content_ref=content_ref,
            uncertainty=0.0,
            value_signal=0.0,
        )


class DataGovernor:
    def __init__(self, config: DataGovernanceConfig):
        self.config = config
        self._seen_hashes: Dict[str, str] = {}
        self._repo_mirror_count: Dict[str, int] = {}

    def check_license(self, license_str: str) -> bool:
        if not self.config.license_whitelist:
            return True
        normalized = license_str.strip().lower().replace(" ", "-")
        return normalized in self.config.license_whitelist

    def check_contamination(self, content: str, benchmark_patterns: Optional[List[str]] = None) -> Dict:
        result = {"contaminated": False, "matches": []}
        if not self.config.contamination_check_enabled:
            return result
        if benchmark_patterns is None:
            return result
        content_lower = content.lower()
        for pattern in benchmark_patterns:
            if pattern.lower() in content_lower:
                result["contaminated"] = True
                result["matches"].append(pattern)
        return result

    def check_dedup(self, content: str, source_id: str = "") -> bool:
        if not self.config.dedup_enabled:
            return True
        content_hash = hashlib.sha256(content.encode("utf-8")).hexdigest()
        if content_hash in self._seen_hashes:
            return False
        self._seen_hashes[content_hash] = source_id
        return True

    def check_mirror_limit(self, repo_ref: str) -> bool:
        count = self._repo_mirror_count.get(repo_ref, 0)
        if count >= self.config.max_mirror_repos:
            return False
        self._repo_mirror_count[repo_ref] = count + 1
        return True

    def validate_episode(self, episode: TrainingEpisode) -> Dict:
        result = {"valid": True, "issues": []}
        if episode.license_class and not self.check_license(episode.license_class):
            result["valid"] = False
            result["issues"].append(f"License not whitelisted: {episode.license_class}")
        if episode.contamination_status == "contaminated":
            result["valid"] = False
            result["issues"].append("Episode marked as contaminated")
        if episode.reproducibility_status == "failed" and self.config.reproducibility_check:
            result["issues"].append("Episode reproducibility failed (warning)")
        return result

    def get_stats(self) -> Dict:
        return {
            "unique_hashes": len(self._seen_hashes),
            "repo_mirrors": dict(self._repo_mirror_count),
        }


class EpisodeAssembler:
    def __init__(self, data_governor: DataGovernor):
        self.governor = data_governor
        self._active_episodes: Dict[str, TrainingEpisode] = {}

    def start_episode(
        self,
        episode_id: str,
        repo_ref: str,
        task_source: str,
        license_class: str = "",
        source: Optional[SourceRecord] = None,
        task: Optional[TaskSpec] = None,
        split: str = "",
        metadata: Optional[Dict[str, Any]] = None,
    ) -> TrainingEpisode:
        episode = TrainingEpisode(
            training_episode_id=episode_id,
            repo_ref=repo_ref,
            task_source=task_source,
            license_class=license_class,
            source=source,
            task=task,
            split=split,
            metadata=metadata or {},
        )
        episode.refresh()
        self._active_episodes[episode_id] = episode
        return episode

    def append_event(self, episode_id: str, event: CodeEvent) -> None:
        if episode_id not in self._active_episodes:
            self.start_episode(episode_id, repo_ref="", task_source="assembled")
        episode = self._active_episodes[episode_id]
        if not event.episode_id:
            event.episode_id = episode_id
        if not event.split:
            event.split = episode.split
        episode.events.append(event)
        episode.refresh()

    def finalize_episode(
        self,
        episode_id: str,
        outcome: str = "",
        final_state_ref: str = "",
    ) -> Optional[TrainingEpisode]:
        episode = self._active_episodes.pop(episode_id, None)
        if episode is None:
            return None

        episode.outcome = outcome
        episode.final_state_ref = final_state_ref
        episode.refresh()

        validation = self.governor.validate_episode(episode)
        if not validation["valid"]:
            return None

        return episode

    def get_active_episode_ids(self) -> List[str]:
        return list(self._active_episodes.keys())

    def build_training_events(self, episode: TrainingEpisode) -> List[CodeEvent]:
        return list(episode.events)


@dataclass
class TrainingManifest:
    created_at: float = field(default_factory=time_mod.time)
    schema_version: str = SCHEMA_VERSION
    dataset_id: str = "tcm_phase2"
    source_records: List[SourceRecord] = field(default_factory=list)
    episodes: List[Dict[str, Any]] = field(default_factory=list)
    checksums: Dict[str, str] = field(default_factory=dict)

    def add_episode(self, episode: TrainingEpisode) -> None:
        episode.refresh()
        entry = episode.to_dict()
        self.episodes.append(entry)
        self.checksums[episode.training_episode_id] = stable_hash(episode.to_dict(include_hash=False))
        if episode.source is not None:
            source_ids = {source.source_id for source in self.source_records}
            if episode.source.source_id not in source_ids:
                self.source_records.append(episode.source)

    def to_dict(self) -> Dict[str, Any]:
        return {
            "schema_version": self.schema_version,
            "created_at": self.created_at,
            "dataset_id": self.dataset_id,
            "num_sources": len(self.source_records),
            "num_episodes": len(self.episodes),
            "source_records": _to_plain(self.source_records),
            "episodes": self.episodes,
            "checksums": self.checksums,
        }

    def validate(self) -> bool:
        for ep in self.episodes:
            eid = ep["training_episode_id"]
            if eid not in self.checksums:
                return False
            ep_without_hash = dict(ep)
            ep_without_hash.pop("content_hash", None)
            if stable_hash(ep_without_hash) != self.checksums[eid]:
                return False
        return True
