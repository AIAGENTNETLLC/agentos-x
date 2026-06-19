"""
Phase2 真 BPE tokenizer 训练脚本（替 T3a 占位 hash token）

功能:
  - 在一批 AgentX episode content 语料上训练字符级 BPE tokenizer
  - vocab_size 固定 = 1024，与 mini_tcm_config.vocab_size 对齐
  - 产物保存到本脚本同目录 agentx_bpe_1024/

用法（首次 or 需要重新训练时）:
    cd /Users/kentlee/project
    PYTHONPATH="产品线/AGENT X/代码" python "产品线/AGENT X/代码/agentx_tcm/training/tokenizer/train_bpe.py"
"""
from __future__ import annotations

import os
import sys

# 确保 agentx_tcm 可导入
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", "..", ".."))
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

from tokenizers import Tokenizer
from tokenizers.models import BPE
from tokenizers.trainers import BpeTrainer
from tokenizers.pre_tokenizers import ByteLevel
from tokenizers.processors import ByteLevel as ByteLevelProcessor
from tokenizers.decoders import ByteLevel as ByteLevelDecoder

VOCAB_SIZE = 1024
SAVE_DIR = os.path.join(_THIS_DIR, "agentx_bpe_1024")


def build_corpus() -> list[str]:
    """构造训练语料 — 涵盖 AgentX episode event 内容的典型文本模式."""
    from agentx_tcm.config import CodeEventType

    corpus: list[str] = []

    # 1. CodeEventType 名称和值
    for et in CodeEventType:
        corpus.append(et.value)
        corpus.append(et.name)

    # 2. 常见 event content 模式（来自 verify_t3a / verify_t3b 合成数据）
    patterns = [
        "ep{i}_type{t}",
        "[pat{i}] final_result type={t} ep={i}",
        "[pat{i}] step={j} type={t} ep={i} detail=work_{j}",
        "diff:{sha}:{hash}",
        "fix(ecc): add missing subscription_period_end",
        "feat(b1-session-device): WP-1 双端点 — device credential + session access 实现",
        "feat(b6-billing): WP-2 B6计费完善 — plan_catalog动态化",
        "requirement observation diff command test lint compile benchmark review user_feedback consolidation",
        "file_0.rs file_1.rs file_2.rs file_3.rs file_4.rs",
        "synth_agent agent_0 agent_1 agent_2",
        "synth://repo git_log synthetic",
        "ep0_slot0 ep1_slot1 ep2_slot2 ep3_slot3",
        "ERROR WARNING INFO DEBUG TRACE",
        "PASS FAIL SKIP BLOCKED",
        "test_outcome error_location runtime_behavior regression_risk",
        "memory_field state_constructor event_encoder temporal_dynamics",
        "cargo check test build run",
        "python pytest mypy flake8 ruff",
        "0 1 2 3 4 5 6 7 8 9",
        "a b c d e f g h i j k l m n o p q r s t u v w x y z",
        "A B C D E F G H I J K L M N O P Q R S T U V W X Y Z",
        "_: = . / \\ ( ) [ ] { } @ # $ % ^ & * + - ! ? , ; < > | ~",
    ]

    for p in patterns:
        corpus.append(p)

    # 3. 数字模板展开（覆盖常见 index / seed 值）
    for i in range(32):
        corpus.append(f"ep{i}_type")
        corpus.append(f"pat{i % 4}")
        corpus.append(f"step={i}")
        corpus.append(f"seq={i}")
        corpus.append(f"agent_{i}")
        corpus.append(f"file_{i}.rs")
        corpus.append(f"slot{i}")

    return corpus


def train_and_save(save_dir: str = SAVE_DIR, vocab_size: int = VOCAB_SIZE) -> Tokenizer:
    """训练 BPE tokenizer 并保存到 save_dir."""
    os.makedirs(save_dir, exist_ok=True)

    # ByteLevel BPE — byte 粒度起步，对任意 UTF-8 内容通用
    tokenizer = Tokenizer(BPE(unk_token="[UNK]"))
    tokenizer.pre_tokenizer = ByteLevel(add_prefix_space=False)
    tokenizer.post_processor = ByteLevelProcessor(trim_offsets=True)
    tokenizer.decoder = ByteLevelDecoder()

    trainer = BpeTrainer(
        vocab_size=vocab_size,
        min_frequency=1,
        special_tokens=["[PAD]", "[UNK]"],
        show_progress=False,
    )

    corpus = build_corpus()
    tokenizer.train_from_iterator(corpus, trainer=trainer)

    save_path = os.path.join(save_dir, "tokenizer.json")
    tokenizer.save(save_path)
    print(f"[train_bpe] saved to {save_path}  vocab_size={tokenizer.get_vocab_size()}")
    return tokenizer


if __name__ == "__main__":
    train_and_save()
