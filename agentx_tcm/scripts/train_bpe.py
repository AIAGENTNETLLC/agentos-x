"""
TCM Phase4 P4-1 — 训练领域 BPE tokenizer
=========================================
根因: 旧 sha256 % vocab(1024) 在真实 content 上碰撞率 100%
     (14994 个唯一 content 字符串全部挤进 1024 个 token 桶)
     → 模型物理上无法区分 event 内容 → multi_slot_acc = 0

本脚本:
  - 从 /tmp/tcm_p2_episodes.jsonl 提取所有真实 event 文本
    字段: event_type / actor / target_ref / content
  - 用 HuggingFace tokenizers 训练 ByteLevel BPE
  - 默认 vocab_size=8192 (可 --vocab-size 参数化)
  - 产物保存到 agentx_tcm/tokenizer/agentx_bpe.json

用法:
    # 本机 (需要 tokenizers 库):
    pip install tokenizers
    python 产品线/AGENT\ X/代码/agentx_tcm/scripts/train_bpe.py

    # 宇 ~/tcm-env (已有 tokenizers):
    cd ~/tcm-env && source bin/activate
    python /path/to/agentx_tcm/scripts/train_bpe.py --vocab-size 8192

    # 自定义数据/保存路径:
    python train_bpe.py \\
        --data /tmp/tcm_p2_episodes.jsonl \\
        --vocab-size 8192 \\
        --out /path/to/agentx_bpe.json
"""
from __future__ import annotations

import argparse
import json
import os
import sys
from typing import Iterator

# ---------------------------------------------------------------------------
# 默认路径
# ---------------------------------------------------------------------------
_SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
_TCM_ROOT = os.path.abspath(os.path.join(_SCRIPT_DIR, ".."))
DEFAULT_DATA = "/tmp/tcm_p2_episodes.jsonl"
DEFAULT_OUT = os.path.join(_TCM_ROOT, "tokenizer", "agentx_bpe.json")
DEFAULT_VOCAB = 8192


# ---------------------------------------------------------------------------
# 语料提取
# ---------------------------------------------------------------------------
def iter_event_texts(jsonl_path: str) -> Iterator[str]:
    """
    从 episode JSONL 提取每条 event 的真实文本行。

    字段真相(P4-1 实测):
      event_type  : 始终非空，8.5 chars 均值  (e.g. "OBSERVATION", "COMMAND")
      actor       : 始终非空，14.4 chars 均值 (e.g. "agent_user", "agent_tool:exec_command")
      target_ref  : 27.4% 非空，11.9 chars    (e.g. "exec_command", "list_files")
      content     : 82.6% 非空，90.3 chars    (真实命令/推理/patch/中文对话)

    拼接策略: 用 " | " 分隔非空字段 → 一条完整 event 文本行
    这样 BPE 学到 event_type/actor 前缀 + content 子词共现模式。
    每条记录产生一行语料(含空 content 的短行也纳入，覆盖 type/actor 词汇)。
    """
    text_fields = ["event_type", "actor", "target_ref", "content"]
    with open(jsonl_path, encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                rec = json.loads(line)
            except json.JSONDecodeError:
                continue
            parts = [rec.get(f, "") for f in text_fields if rec.get(f, "").strip()]
            if parts:
                yield " | ".join(parts)


def collect_corpus(jsonl_path: str) -> list[str]:
    """收集全部语料行，并去重保留顺序(长文本减少重复训练)。"""
    seen: set[str] = set()
    corpus: list[str] = []
    for text in iter_event_texts(jsonl_path):
        if text not in seen:
            seen.add(text)
            corpus.append(text)
    return corpus


# ---------------------------------------------------------------------------
# 训练
# ---------------------------------------------------------------------------
def train(data_path: str, out_path: str, vocab_size: int) -> None:
    try:
        from tokenizers import Tokenizer
        from tokenizers.models import BPE
        from tokenizers.trainers import BpeTrainer
        from tokenizers.pre_tokenizers import ByteLevel
        from tokenizers.processors import ByteLevel as ByteLevelProcessor
        from tokenizers.decoders import ByteLevel as ByteLevelDecoder
    except ImportError:
        print(
            "[train_bpe] ERROR: `tokenizers` 库未安装。\n"
            "  本机安装: pip install tokenizers\n"
            "  宇上训练: source ~/tcm-env/bin/activate && pip install tokenizers\n"
            "  脚本已就绪，装库后直接重跑即可。",
            file=sys.stderr,
        )
        sys.exit(1)

    print(f"[train_bpe] 读取语料: {data_path}")
    corpus = collect_corpus(data_path)
    print(f"[train_bpe] 去重后语料行数: {len(corpus)}")
    if not corpus:
        print("[train_bpe] ERROR: 语料为空，请检查数据路径。", file=sys.stderr)
        sys.exit(1)

    # ByteLevel BPE — byte 粒度起步，对任意 UTF-8 (含中文/命令/代码) 通用
    tokenizer = Tokenizer(BPE(unk_token="[UNK]"))
    tokenizer.pre_tokenizer = ByteLevel(add_prefix_space=False)
    tokenizer.post_processor = ByteLevelProcessor(trim_offsets=True)
    tokenizer.decoder = ByteLevelDecoder()

    trainer = BpeTrainer(
        vocab_size=vocab_size,
        min_frequency=2,           # 至少出现 2 次才纳入 vocab
        special_tokens=["[PAD]", "[UNK]", "[BOS]", "[EOS]"],
        show_progress=True,
    )

    print(f"[train_bpe] 开始训练 BPE vocab_size={vocab_size} ...")
    tokenizer.train_from_iterator(corpus, trainer=trainer)

    actual_vocab = tokenizer.get_vocab_size()
    print(f"[train_bpe] 训练完成，实际 vocab_size={actual_vocab}")

    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    tokenizer.save(out_path)
    print(f"[train_bpe] tokenizer 已保存: {out_path}")

    # ---------------------------------------------------------------------------
    # 碰撞对比 & encode 样例 (统计)
    # ---------------------------------------------------------------------------
    _report_collision_comparison(data_path, tokenizer, out_path)


def _report_collision_comparison(data_path: str, tokenizer, out_path: str) -> None:
    """对比 sha256%1024 碰撞率 vs BPE encode 样例。"""
    import hashlib

    unique_contents: list[str] = []
    seen: set[str] = set()
    with open(data_path, encoding="utf-8") as fh:
        for line in fh:
            try:
                rec = json.loads(line)
            except json.JSONDecodeError:
                continue
            c = rec.get("content", "").strip()
            if c and c not in seen:
                seen.add(c)
                unique_contents.append(c)

    N = len(unique_contents)
    print(f"\n[碰撞分析] 唯一 content 字符串: {N}")

    # 旧: sha256 % 1024
    buckets_old: dict[int, int] = {}
    for c in unique_contents:
        h = int(hashlib.sha256(c.encode()).hexdigest(), 16) % 1024
        buckets_old[h] = buckets_old.get(h, 0) + 1
    collide_old = sum(v for v in buckets_old.values() if v > 1)
    old_pct = collide_old / N * 100 if N else 0
    print(f"  旧 sha256%1024 : {collide_old}/{N} 条 content 发生碰撞 = {old_pct:.1f}%")
    print(f"    (1024 个桶，平均每桶 {N/1024:.1f} 条，模型无法区分同桶内容)")

    # 新: BPE encode → token id 序列
    seq_set: set[tuple] = set()
    collide_new = 0
    for c in unique_contents:
        enc = tokenizer.encode(c)
        seq = tuple(enc.ids)
        if seq in seq_set:
            collide_new += 1
        seq_set.add(seq)
    new_pct = collide_new / N * 100 if N else 0
    print(f"  新 BPE-8192    : {collide_new}/{N} 条 content 产生相同 token 序列 = {new_pct:.2f}%")
    print(f"    (每条 content 编码为独立 token 序列，模型能逐 token 学习内容)")

    # Encode 样例
    print("\n[encode 样例] 3 条真实 content → BPE token 序列 (前 20 tokens):")
    samples = unique_contents[:3]
    for i, s in enumerate(samples):
        enc = tokenizer.encode(s)
        ids = enc.ids[:20]
        tokens = enc.tokens[:20]
        print(f"  [{i}] {repr(s[:60])}...")
        print(f"       ids   = {ids}")
        print(f"       tokens= {tokens}")
        print()

    print(f"[train_bpe] tokenizer 路径: {out_path}")
    print("[train_bpe] P4-1 完成。P4-2 将基于此 tokenizer 重写 episode_dataset._event_to_tokens。")


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------
def main() -> None:
    parser = argparse.ArgumentParser(description="Train domain BPE tokenizer for TCM AgentX events")
    parser.add_argument("--data", default=DEFAULT_DATA, help=f"Episode JSONL path (default: {DEFAULT_DATA})")
    parser.add_argument("--out", default=DEFAULT_OUT, help=f"Output tokenizer JSON path (default: {DEFAULT_OUT})")
    parser.add_argument("--vocab-size", type=int, default=DEFAULT_VOCAB, help=f"BPE vocab size (default: {DEFAULT_VOCAB})")
    args = parser.parse_args()

    train(data_path=args.data, out_path=args.out, vocab_size=args.vocab_size)


if __name__ == "__main__":
    main()
