import dataclasses
import os
from dataclasses import dataclass, field
from enum import Enum
from typing import Tuple, Optional


def get_tcm_data_root() -> str:
    return os.environ.get("TCM_DATA_ROOT", "/Users/kentlee/tcm-data")


def default_tcm_path(*parts: str) -> str:
    return os.path.join(get_tcm_data_root(), *parts)


class TemporalDynamicsType(Enum):
    LTC = "ltc"
    CFC = "cfc"
    LIQUID_S4 = "liquid_s4"
    LSTM = "lstm"
    GRU = "gru"
    SSM = "ssm"


class CodeEventType(Enum):
    REQUIREMENT = "requirement"
    OBSERVATION = "observation"
    DIFF = "diff"
    COMMAND = "command"
    TEST = "test"
    LINT = "lint"
    COMPILE = "compile"
    BENCHMARK = "benchmark"
    REVIEW = "review"
    USER_FEEDBACK = "user_feedback"
    CONSOLIDATION = "consolidation"


class MemoryType(Enum):
    WORKING_TRACE = "working_trace"
    EPISODIC = "episodic"
    SEMANTIC = "semantic"
    PROCEDURAL = "procedural"
    VALUE = "value"
    COUNTEREXAMPLE = "counterexample"


class ActionType(Enum):
    INSPECT = "inspect"
    EDIT = "edit"
    TEST = "test"
    REVERT = "revert"
    ASK = "ask"
    WAIT = "wait"
    VERIFY = "verify"
    SIMULATE = "simulate"
    REMEMBER = "remember"
    CONSOLIDATE = "consolidate"


class PredictionHorizon(Enum):
    IMMEDIATE = "immediate"
    SHORT = "short"
    MEDIUM = "medium"
    LONG = "long"


class PredictionType(Enum):
    TEST_OUTCOME = "test_outcome"
    ERROR_LOCATION = "error_location"
    RUNTIME_BEHAVIOR = "runtime_behavior"
    REGRESSION_RISK = "regression_risk"
    PERFORMANCE_DELTA = "performance_delta"
    ACTION_VALUE = "action_value"
    MAINTENANCE_RISK = "maintenance_risk"


class FeedbackSourceType(Enum):
    TEST = "test"
    COMPILE = "compile"
    LINT = "lint"
    BENCHMARK = "benchmark"
    RUNTIME = "runtime"
    REVIEW = "review"
    USER = "user"
    DELAYED_REGRESSION = "delayed_regression"


class PredictionStatus(Enum):
    PENDING = 0
    CONFIRMED = 1
    REFUTED = 2
    EXPIRED = 3


class ErrorCategory(Enum):
    SYNTAX = "syntax"
    TYPE = "type"
    LOGIC = "logic"
    DEPENDENCY = "dependency"
    PERFORMANCE = "performance"
    SECURITY = "security"
    TEST_EXPECTATION = "test_expectation"


@dataclass
class EventEncoderConfig:
    event_dim: int = 512
    actor_dim: int = 128
    action_dim: int = 128
    object_dim: int = 128
    context_dim: int = 256
    time_dim: int = 64
    uncertainty_dim: int = 32
    value_signal_dim: int = 32
    num_event_types: int = 11
    max_event_sequence: int = 512


@dataclass
class StateConstructorConfig:
    state_dim: int = 1024
    repo_state_dim: int = 512
    task_state_dim: int = 512
    goal_dim: int = 256
    constraint_dim: int = 256
    confidence_dim: int = 64
    num_state_heads: int = 8
    num_state_layers: int = 4
    dropout: float = 0.1


@dataclass
class MemoryFieldConfig:
    memory_dim: int = 512
    num_memory_types: int = 6
    max_working_traces: int = 64
    max_episodic_memories: int = 4096
    max_semantic_memories: int = 8192
    max_procedural_memories: int = 2048
    max_value_memories: int = 1024
    max_counterexample_memories: int = 2048
    decay_base_rate: float = 0.01
    consolidation_threshold: float = 0.7
    retrieval_top_k: int = 16
    memory_head_dim: int = 64
    num_memory_heads: int = 8


@dataclass
class PredictionConfig:
    prediction_dim: int = 512
    max_predictions: int = 32
    num_prediction_heads: int = 4
    num_prediction_types: int = 7
    prediction_horizon_steps: Tuple[int, ...] = (1, 4, 16, 64)
    confidence_threshold: float = 0.3


@dataclass
class ActionSelectorConfig:
    num_actions: int = 10
    action_dim: int = 256
    goal_dim: int = 256
    risk_dim: int = 64
    time_cost_dim: int = 64
    num_selection_layers: int = 2
    exploration_rate: float = 0.1


@dataclass
class FeedbackConfig:
    feedback_dim: int = 512
    error_dim: int = 256
    attribution_dim: int = 256
    num_feedback_sources: int = 8
    num_error_categories: int = 7
    num_credit_layers: int = 3
    max_feedback_history: int = 128
    credit_decay_rate: float = 0.95


@dataclass
class ConsolidationConfig:
    consolidation_dim: int = 512
    episodic_to_semantic_threshold: int = 3
    error_consolidation_weight: float = 2.0
    value_update_rate: float = 0.01
    slow_parameter_update_rate: float = 0.001
    max_consolidation_batch: int = 64


@dataclass
class TemporalDynamicsConfig:
    dynamics_type: TemporalDynamicsType = TemporalDynamicsType.LTC
    hidden_dim: int = 512
    ode_solver_method: str = "euler"
    ode_solver_step: float = 0.1
    time_constant_min: float = 0.01
    time_constant_max: float = 10.0
    num_ode_layers: int = 2
    use_closed_form: bool = True
    ssm_state_dim: int = 64
    ssm_dt_min: float = 0.001
    ssm_dt_max: float = 0.1


@dataclass
class LossWeightsConfig:
    language_modeling: float = 1.0
    event_prediction: float = 1.0
    state_transition: float = 1.0
    test_outcome: float = 1.0
    error_localization: float = 0.8
    memory_retrieval: float = 0.5
    temporal_ordering: float = 0.5
    credit_assignment: float = 0.8
    uncertainty_calibration: float = 0.3
    action_selection: float = 0.5
    consolidation_quality: float = 0.3
    behavior_preservation: float = 0.5
    maintenance_risk: float = 0.3
    energy_time_cost: float = 0.1
    # P2-2 新增监督头权重
    multi_slot_lm: float = 1.5          # 细粒度多 token 监督：高权重逼模型真正理解 event 内容
    memory_retrieval_contrastive: float = 1.0  # 记忆对比监督：逼出 no_memory ablation 贡献
    value_signal: float = 0.5           # 价值信号监督：user 说的最重要 + 关键词权重


class TrainingPhase(Enum):
    PHASE_0 = "phase_0_cleanup"
    PHASE_1 = "phase_1_mini_proof"
    PHASE_2 = "phase_2_agent_lab"
    PHASE_3 = "phase_3_medium_scale"
    PHASE_4 = "phase_4_moe_general"
    PHASE_5 = "phase_5_frontier"


class GoNoGoStatus(Enum):
    PENDING = "pending"
    GO = "go"
    NO_GO = "no_go"
    CONDITIONAL = "conditional"


@dataclass
class GoNoGoCriterion:
    metric_name: str
    threshold: float
    comparison: str = "gte"
    ablation_delta: float = 0.0


@dataclass
class SandboxConfig:
    enabled: bool = True
    timeout_seconds: int = 300
    max_memory_mb: int = 4096
    allowed_commands: tuple = ("python3", "pytest", "mypy", "flake8", "ruff", "cargo", "npm", "go", "git")
    capture_stdout: bool = True
    capture_stderr: bool = True
    working_dir: str = field(default_factory=lambda: default_tcm_path("sandbox"))


@dataclass
class DataGovernanceConfig:
    license_whitelist: tuple = ("mit", "apache-2.0", "bsd-2-clause", "bsd-3-clause", "0bsd", "unlicense")
    contamination_check_enabled: bool = True
    dedup_enabled: bool = True
    dedup_jaccard_threshold: float = 0.85
    max_mirror_repos: int = 3
    reproducibility_check: bool = True


@dataclass
class AutoTrainConfig:
    phase: TrainingPhase = TrainingPhase.PHASE_1
    auto_save: bool = True
    auto_eval_interval: int = 1000
    auto_eval_after_epoch: bool = True
    go_no_go_criteria: tuple = ()
    max_retries_on_failure: int = 3
    checkpoint_on_go: bool = True
    rollback_on_no_go: bool = True
    data_governance: DataGovernanceConfig = field(default_factory=DataGovernanceConfig)
    sandbox: SandboxConfig = field(default_factory=SandboxConfig)
    early_stopping_patience: int = 5
    early_stopping_metric: str = "total"
    early_stopping_delta: float = 0.001
    log_to_wandb: bool = False
    wandb_project: str = "tcm-training"
    wandb_entity: str = ""
    export_training_manifest: bool = True


@dataclass
class TCMConfig:
    model_type: str = "tcm"
    vocab_size: int = 128000
    hidden_size: int = 2048
    num_layers: int = 12
    dtype: str = "bfloat16"
    max_sequence_length: int = 8192
    max_temporal_horizon: int = 1048576

    event_encoder: EventEncoderConfig = field(default_factory=EventEncoderConfig)
    state_constructor: StateConstructorConfig = field(default_factory=StateConstructorConfig)
    memory_field: MemoryFieldConfig = field(default_factory=MemoryFieldConfig)
    prediction: PredictionConfig = field(default_factory=PredictionConfig)
    action_selector: ActionSelectorConfig = field(default_factory=ActionSelectorConfig)
    feedback: FeedbackConfig = field(default_factory=FeedbackConfig)
    consolidation: ConsolidationConfig = field(default_factory=ConsolidationConfig)
    temporal_dynamics: TemporalDynamicsConfig = field(default_factory=TemporalDynamicsConfig)
    loss_weights: LossWeightsConfig = field(default_factory=LossWeightsConfig)
    auto_train: AutoTrainConfig = field(default_factory=AutoTrainConfig)

    rope_theta: float = 1000000.0
    rms_norm_eps: float = 1e-6
    initializer_range: float = 0.02

    use_flash_attention: bool = True
    gradient_checkpointing: bool = False

    def to_dict(self) -> dict:
        result = {}
        for k, v in dataclasses.asdict(self).items():
            if isinstance(v, dict):
                result[k] = v
            elif isinstance(v, (list, tuple)):
                result[k] = list(v)
            else:
                result[k] = v
        return result

    @classmethod
    def from_dict(cls, d: dict) -> "TCMConfig":
        config = cls()
        for k, v in d.items():
            if hasattr(config, k):
                attr = getattr(config, k)
                if dataclasses.is_dataclass(attr) and isinstance(v, dict):
                    for sk, sv in v.items():
                        if hasattr(attr, sk):
                            if isinstance(sv, str) and sk == "dynamics_type":
                                setattr(attr, sk, TemporalDynamicsType(sv))
                            else:
                                setattr(attr, sk, sv)
                elif isinstance(v, (list, tuple)) and k == "prediction_horizon_steps":
                    setattr(config, k, tuple(v))
                else:
                    setattr(config, k, v)
        return config


def mini_tcm_config() -> "TCMConfig":
    """Mini-TCM preset：面向 AgentX 当家镜像本地 CPU 推理 + tiny smoke 训练。

    目标：轻量参数·CPU 秒级 forward·tiny batch 训练可跑。
    别改此函数改全局默认——全量 config 保留，mini 独立。

    参数缩减说明（对比全量默认值）：
    - vocab_size: 128000 → 8192  (P4-2 接入 BPE tokenizer agentx_bpe.json，与 BPE 词表对齐)
    - hidden_size: 2048 → 256
    - num_layers: 12 → 2
    - max_sequence_length: 8192 → 64
    - event_encoder.event_dim: 512 → 64
    - event_encoder.max_event_sequence: 512 → 64
    - state_constructor.state_dim: 1024 → 128
    - state_constructor.num_state_heads: 8 → 2
    - state_constructor.num_state_layers: 4 → 2
    - memory_field.memory_dim: 512 → 64
    - memory_field.num_memory_heads: 8 → 2
    - memory_field.max_working_traces: 64 → 8
    - memory_field.max_episodic_memories: 4096 → 64
    - memory_field.max_semantic_memories: 8192 → 64
    - memory_field.max_procedural_memories: 2048 → 32
    - memory_field.max_value_memories: 1024 → 32
    - memory_field.max_counterexample_memories: 2048 → 64
    - memory_field.retrieval_top_k: 16 → 4
    - memory_field.memory_head_dim: 64 → 32
    - prediction.prediction_dim: 512 → 64
    - prediction.num_prediction_heads: 4 → 2
    - prediction.max_predictions: 32 → 4
    - action_selector.action_dim: 256 → 64
    - action_selector.goal_dim: 256 → 64
    - feedback.feedback_dim: 512 → 64
    - feedback.error_dim: 256 → 64
    - feedback.attribution_dim: 256 → 64
    - consolidation.consolidation_dim: 512 → 64
    - temporal_dynamics.hidden_dim: 512 → 64
    - use_flash_attention: True → False (CPU 无 flash attn)
    """
    cfg = TCMConfig(
        vocab_size=8192,
        hidden_size=256,
        num_layers=2,
        max_sequence_length=64,
        max_temporal_horizon=4096,
        use_flash_attention=False,
        dtype="float32",
    )
    cfg.event_encoder = EventEncoderConfig(
        event_dim=64,
        actor_dim=32,
        action_dim=32,
        object_dim=32,
        context_dim=32,
        time_dim=16,
        uncertainty_dim=8,
        value_signal_dim=8,
        num_event_types=11,
        max_event_sequence=64,
    )
    cfg.state_constructor = StateConstructorConfig(
        state_dim=128,
        repo_state_dim=64,
        task_state_dim=64,
        goal_dim=64,
        constraint_dim=64,
        confidence_dim=16,
        num_state_heads=2,
        num_state_layers=2,
        dropout=0.0,
    )
    cfg.memory_field = MemoryFieldConfig(
        memory_dim=64,
        num_memory_types=6,
        max_working_traces=8,
        max_episodic_memories=64,
        max_semantic_memories=64,
        max_procedural_memories=32,
        max_value_memories=32,
        max_counterexample_memories=64,
        decay_base_rate=0.01,
        consolidation_threshold=0.7,
        retrieval_top_k=4,
        memory_head_dim=32,
        num_memory_heads=2,
    )
    cfg.prediction = PredictionConfig(
        prediction_dim=64,
        max_predictions=4,
        num_prediction_heads=2,
        num_prediction_types=7,
        prediction_horizon_steps=(1, 4, 16, 64),
        confidence_threshold=0.3,
    )
    cfg.action_selector = ActionSelectorConfig(
        num_actions=10,
        action_dim=64,
        goal_dim=64,
        risk_dim=16,
        time_cost_dim=16,
        num_selection_layers=2,
        exploration_rate=0.1,
    )
    cfg.feedback = FeedbackConfig(
        feedback_dim=64,
        error_dim=64,
        attribution_dim=64,
        num_feedback_sources=8,
        num_error_categories=7,
        num_credit_layers=2,
        max_feedback_history=16,
        credit_decay_rate=0.95,
    )
    cfg.consolidation = ConsolidationConfig(
        consolidation_dim=64,
        episodic_to_semantic_threshold=3,
        error_consolidation_weight=2.0,
        value_update_rate=0.01,
        slow_parameter_update_rate=0.001,
        max_consolidation_batch=8,
    )
    cfg.temporal_dynamics = TemporalDynamicsConfig(
        dynamics_type=TemporalDynamicsType.LTC,
        hidden_dim=64,
        ode_solver_method="euler",
        ode_solver_step=0.1,
        time_constant_min=0.01,
        time_constant_max=10.0,
        num_ode_layers=2,
        use_closed_form=True,
    )
    return cfg


def medium_tcm_config() -> "TCMConfig":
    """Medium-TCM preset：验证「模型容量是否为瓶颈」。

    背景：数据已够(Claude会话1589ep·无泄漏eval>train)但 mini(2.47M) multi_slot_acc=0,
    瓶颈疑似转移到模型容量。本 preset 按 mini 比例放大 2-4x 关键维度(宇 RTX3060 可训),
    看 multi_slot_acc 能否随规模真实爬升。vocab 8192 不变(BPE对齐)。
    """
    cfg = TCMConfig(
        vocab_size=8192,
        hidden_size=512,
        num_layers=6,
        max_sequence_length=64,
        max_temporal_horizon=4096,
        use_flash_attention=False,
        dtype="float32",
    )
    cfg.event_encoder = EventEncoderConfig(
        event_dim=256, actor_dim=128, action_dim=128, object_dim=128,
        context_dim=128, time_dim=64, uncertainty_dim=16, value_signal_dim=16,
        num_event_types=11, max_event_sequence=64,
    )
    cfg.state_constructor = StateConstructorConfig(
        state_dim=512, repo_state_dim=256, task_state_dim=256, goal_dim=256,
        constraint_dim=256, confidence_dim=32, num_state_heads=4, num_state_layers=4, dropout=0.0,
    )
    cfg.memory_field = MemoryFieldConfig(
        memory_dim=256, num_memory_types=6, max_working_traces=32,
        max_episodic_memories=256, max_semantic_memories=256, max_procedural_memories=64,
        max_value_memories=64, max_counterexample_memories=128, decay_base_rate=0.01,
        consolidation_threshold=0.7, retrieval_top_k=8, memory_head_dim=64, num_memory_heads=4,
    )
    cfg.prediction = PredictionConfig(
        prediction_dim=256, max_predictions=8, num_prediction_heads=4,
        num_prediction_types=7, prediction_horizon_steps=(1, 4, 16, 64), confidence_threshold=0.3,
    )
    cfg.action_selector = ActionSelectorConfig(
        num_actions=10, action_dim=128, goal_dim=256, risk_dim=32, time_cost_dim=32,
        num_selection_layers=3, exploration_rate=0.1,
    )
    cfg.feedback = FeedbackConfig(
        feedback_dim=128, error_dim=128, attribution_dim=128, num_feedback_sources=8,
        num_error_categories=7, num_credit_layers=3, max_feedback_history=16, credit_decay_rate=0.95,
    )
    cfg.consolidation = ConsolidationConfig(
        consolidation_dim=128, episodic_to_semantic_threshold=3, error_consolidation_weight=2.0,
        value_update_rate=0.01, slow_parameter_update_rate=0.001, max_consolidation_batch=8,
    )
    cfg.temporal_dynamics = TemporalDynamicsConfig(
        dynamics_type=TemporalDynamicsType.LTC, hidden_dim=128, ode_solver_method="euler",
        ode_solver_step=0.1, time_constant_min=0.01, time_constant_max=10.0,
        num_ode_layers=2, use_closed_form=True,
    )
    return cfg


def full_tcm_config() -> "TCMConfig":
    """原版全量架构(hidden2048/layers12·TCMConfig 默认)·vocab 用 BPE 8192 对齐数据。

    实测 183M·宇 RTX3060 12G 可训(fp32 ~3G)。= kent 的「未来大语言模型」原版架构。
    测规模上来(mini6M→medium42M→full183M)TCM 作为 LLM 的语言建模/预测能力能否真实爬升。
    """
    cfg = TCMConfig()
    cfg.vocab_size = 8192
    return cfg
