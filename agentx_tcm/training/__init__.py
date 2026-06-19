from .data import (
    CandidateAction,
    CodeEventDataProcessor,
    DataGovernor,
    EpisodeAssembler,
    ExecutionFeedback,
    EpisodeLabels,
    EpisodeQuality,
    MockTeacherProvider,
    SourceRecord,
    TaskSpec,
    TeacherProvider,
    TeacherRecorder,
    TeacherRequest,
    TeacherResponse,
    TeacherRun,
    TrainingManifest,
)
from .collector import CollectorSeed, CollectionResult, GitInternetDatasetCollector
from .sandbox import SandboxRunner, PatchEvaluator


def __getattr__(name):
    lazy = {
        "TCMLoss": ".losses",
        "TCMTrainer": ".trainer",
        "TCMEvaluator": ".evaluator",
        "AblationConfig": ".evaluator",
        "EvalResult": ".evaluator",
        "AutoTrainPipeline": ".pipeline",
        "PipelineState": ".pipeline",
    }
    if name in lazy:
        import importlib
        mod = importlib.import_module(lazy[name], __package__)
        return getattr(mod, name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
