import os
import torch
import torch.distributed as dist
from torch.nn.parallel import DistributedDataParallel as DDP
from torch.distributed.fsdp import FullyShardedDataParallel as FSDP
from torch.distributed.fsdp import MixedPrecision, ShardingStrategy

from ..config import TCMConfig
from ..model.tcm_model import TCMModel

from typing import Optional


class TCMDDP:
    def __init__(
        self,
        config: TCMConfig,
        device: str = "cuda",
        backend: str = "nccl",
    ):
        self.config = config
        self.device = device
        self.backend = backend
        self.model = None
        self.ddp_model = None

    def setup(self) -> None:
        if not dist.is_initialized():
            dist.init_process_group(backend=self.backend)

        local_rank = int(os.environ.get("LOCAL_RANK", 0))
        torch.cuda.set_device(local_rank)
        self.device = f"cuda:{local_rank}"

        self.model = TCMModel(self.config).to(self.device)
        self.ddp_model = DDP(
            self.model,
            device_ids=[local_rank],
            output_device=local_rank,
        )

    def get_model(self) -> DDP:
        return self.ddp_model

    def cleanup(self) -> None:
        if dist.is_initialized():
            dist.destroy_process_group()


class TCMFSDP:
    def __init__(
        self,
        config: TCMConfig,
        device: str = "cuda",
        backend: str = "nccl",
        sharding_strategy: str = "full_shard",
        use_mixed_precision: bool = True,
    ):
        self.config = config
        self.device = device
        self.backend = backend
        self.sharding_strategy = sharding_strategy
        self.use_mixed_precision = use_mixed_precision
        self.model = None
        self.fsdp_model = None

    def setup(self) -> None:
        if not dist.is_initialized():
            dist.init_process_group(backend=self.backend)

        local_rank = int(os.environ.get("LOCAL_RANK", 0))
        torch.cuda.set_device(local_rank)
        self.device = f"cuda:{local_rank}"

        self.model = TCMModel(self.config)

        strategy_map = {
            "full_shard": ShardingStrategy.FULL_SHARD,
            "shard_grad_op": ShardingStrategy.SHARD_GRAD_OP,
            "no_shard": ShardingStrategy.NO_SHARD,
        }

        mixed_precision = None
        if self.use_mixed_precision:
            mixed_precision = MixedPrecision(
                param_dtype=torch.bfloat16,
                reduce_dtype=torch.bfloat16,
                buffer_dtype=torch.bfloat16,
            )

        self.fsdp_model = FSDP(
            self.model,
            sharding_strategy=strategy_map.get(
                self.sharding_strategy, ShardingStrategy.FULL_SHARD
            ),
            mixed_precision=mixed_precision,
            device_id=local_rank,
        )

    def get_model(self) -> FSDP:
        return self.fsdp_model

    def cleanup(self) -> None:
        if dist.is_initialized():
            dist.destroy_process_group()
