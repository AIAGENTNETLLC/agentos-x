import os
from dataclasses import dataclass, field
from typing import Optional, List

from ..config import default_tcm_path


@dataclass
class GPUConfig:
    gpu_type: str = "A100"
    gpu_memory_gb: int = 80
    gpus_per_node: int = 8
    gpu_count: int = 8


@dataclass
class NetworkConfig:
    interconnect: str = "nvlink"
    bandwidth_gbps: float = 600.0
    rdma_enabled: bool = True


@dataclass
class StorageConfig:
    model_storage_path: str = field(default_factory=lambda: default_tcm_path("models"))
    checkpoint_path: str = field(default_factory=lambda: default_tcm_path("checkpoints"))
    data_path: str = field(default_factory=lambda: default_tcm_path("datasets", "training"))
    shared_storage_type: str = "nfs"
    storage_capacity_tb: float = 10.0


@dataclass
class TrainingConfig:
    micro_batch_size: int = 1
    global_batch_size: int = 64
    gradient_accumulation_steps: int = 8
    sequence_length: int = 8192
    max_steps: int = 100000
    warmup_steps: int = 2000
    learning_rate: float = 1e-4
    weight_decay: float = 0.01
    max_grad_norm: float = 1.0
    use_flash_attention: bool = True
    use_mixed_precision: bool = True
    dtype: str = "bfloat16"


@dataclass
class AutoLaunchConfig:
    enabled: bool = False
    pipeline_script: str = ""
    num_epochs: int = 1
    eval_interval: int = 1000
    ablation_enabled: bool = False
    sandbox_enabled: bool = False
    wandb_enabled: bool = False
    resume_from_checkpoint: str = ""
    failure_notification_cmd: str = ""
    success_notification_cmd: str = ""


@dataclass
class ClusterConfig:
    cluster_name: str = "tcm-training"
    num_nodes: int = 1
    master_addr: str = "localhost"
    master_port: int = 29500
    gpu: GPUConfig = field(default_factory=GPUConfig)
    network: NetworkConfig = field(default_factory=NetworkConfig)
    storage: StorageConfig = field(default_factory=StorageConfig)
    training: TrainingConfig = field(default_factory=TrainingConfig)
    auto_launch: AutoLaunchConfig = field(default_factory=AutoLaunchConfig)

    backend: str = "nccl"
    distributed_strategy: str = "fsdp"

    node_rank: int = 0
    world_size: int = 8

    log_dir: str = "/data/logs"
    wandb_project: Optional[str] = None
    wandb_entity: Optional[str] = None

    def get_launch_command(self, script_path: str) -> str:
        cmd_parts = [
            f"torchrun",
            f"--nnodes={self.num_nodes}",
            f"--nproc_per_node={self.gpu.gpus_per_node}",
            f"--master_addr={self.master_addr}",
            f"--master_port={self.master_port}",
            f"--node_rank={self.node_rank}",
            f"--rdzv_id={self.cluster_name}",
            f"--rdzv_backend=c10d",
        ]
        cmd_parts.append(script_path)
        return " \\\n  ".join(cmd_parts)

    def get_auto_train_command(self) -> str:
        if not self.auto_launch.enabled or not self.auto_launch.pipeline_script:
            return ""
        cmd = self.get_launch_command(self.auto_launch.pipeline_script)
        parts = [cmd]
        parts.append(f"--num-epochs {self.auto_launch.num_epochs}")
        parts.append(f"--eval-interval {self.auto_launch.eval_interval}")
        if self.auto_launch.ablation_enabled:
            parts.append("--ablation")
        if self.auto_launch.sandbox_enabled:
            parts.append("--sandbox")
        if self.auto_launch.wandb_enabled:
            parts.append("--wandb")
        if self.auto_launch.resume_from_checkpoint:
            parts.append(f"--resume {self.auto_launch.resume_from_checkpoint}")
        return " \\\n  ".join(parts)

    def get_environment_vars(self) -> dict:
        env = {
            "MASTER_ADDR": self.master_addr,
            "MASTER_PORT": str(self.master_port),
            "NODE_RANK": str(self.node_rank),
            "WORLD_SIZE": str(self.world_size),
            "NCCL_DEBUG": "INFO",
            "NCCL_IB_DISABLE": "0" if self.network.rdma_enabled else "1",
            "CUDA_DEVICE_MAX_CONNECTIONS": "1",
            "TCM_OUTPUT_DIR": self.storage.checkpoint_path,
            "TCM_DATA_DIR": self.storage.data_path,
            "TCM_LOG_DIR": self.log_dir,
        }
        if self.training.use_mixed_precision:
            env["NVIDIA_TF32_OVERRIDE"] = "1"
        if self.auto_launch.enabled:
            env["TCM_AUTO_TRAIN"] = "1"
        return env

    def estimate_memory_per_gpu(self, model_params_b: float) -> dict:
        bytes_per_param = 2 if self.training.dtype == "bfloat16" else 4
        model_memory_gb = (model_params_b * 1e9 * bytes_per_param) / (1024 ** 3)

        seq_len = self.training.sequence_length
        batch_size = self.training.micro_batch_size
        activation_memory_gb = (batch_size * seq_len * 4096 * 2) / (1024 ** 3)

        optimizer_memory_gb = model_memory_gb * (16 / bytes_per_param)

        gradient_memory_gb = model_memory_gb

        total_per_gpu = model_memory_gb + activation_memory_gb + optimizer_memory_gb + gradient_memory_gb

        if self.distributed_strategy == "fsdp":
            total_per_gpu /= self.gpu.gpus_per_node

        return {
            "model_memory_gb": model_memory_gb,
            "activation_memory_gb": activation_memory_gb,
            "optimizer_memory_gb": optimizer_memory_gb,
            "gradient_memory_gb": gradient_memory_gb,
            "total_per_gpu_gb": total_per_gpu,
            "gpu_memory_gb": self.gpu.gpu_memory_gb,
            "fits_on_gpu": total_per_gpu <= self.gpu.gpu_memory_gb,
        }
