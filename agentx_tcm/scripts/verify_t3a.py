"""
T3a 训练全链路打通验证脚本

Part A: 合成数据端到端 — 构造 TrainingEpisode → EpisodeSequenceDataset → DataLoader
         → TCMModel + TCMLoss → AdamW 训练 ~150 步 → 断言 loss 下降 >=30%
Part B: collector 真实 git 数据 — 对本地仓做 git log, 构造真实 TrainingEpisode 训练

用法:
    cd /Users/kentlee/project
    PYTHONPATH="产品线/AGENT X/代码" python "产品线/AGENT X/代码/agentx_tcm/scripts/verify_t3a.py"
"""
import sys
import os

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))  # 产品线/AGENT X/代码/
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

import hashlib
import subprocess
import time as time_mod
from typing import List

import torch
from torch.optim import AdamW
from torch.utils.data import DataLoader

from agentx_tcm.config import mini_tcm_config
from agentx_tcm.model.tcm_model import TCMModel
from agentx_tcm.training.losses import TCMLoss
from agentx_tcm.training.data import (
    CodeEvent, CodeEventType, TrainingEpisode,
    stable_id, stable_hash,
)
from agentx_tcm.training.episode_dataset import EpisodeSequenceDataset, collate_episode_batch


# ────────────────────────────────────────────────────────────────────────────
# 工具
# ────────────────────────────────────────────────────────────────────────────

def _make_loss_fn(cfg):
    return TCMLoss(
        config=cfg.loss_weights,
        state_dim=cfg.state_constructor.state_dim,
        prediction_dim=cfg.prediction.prediction_dim,
        memory_dim=cfg.memory_field.memory_dim,
        attribution_dim=cfg.feedback.attribution_dim,
        vocab_size=cfg.vocab_size,
    )


def _train_loop(
    model: TCMModel,
    loss_fn: TCMLoss,
    loader: DataLoader,
    steps: int = 150,
    lr: float = 1e-3,
) -> List[float]:
    """训练 steps 步，返回每步 loss 列表."""
    optimizer = AdamW(model.parameters(), lr=lr)
    model.train()
    losses_recorded = []
    data_iter = iter(loader)
    for step in range(steps):
        try:
            batch = next(data_iter)
        except StopIteration:
            data_iter = iter(loader)
            batch = next(data_iter)

        labels = batch.pop("labels")
        optimizer.zero_grad()
        out = model(**batch, labels=labels)
        loss_dict = loss_fn(out, labels=labels)
        total = loss_dict["total"]
        total.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        optimizer.step()
        losses_recorded.append(total.item())

        if step % 30 == 0 or step == steps - 1:
            print(f"  step={step:4d}  loss={total.item():.4f}")

    return losses_recorded


def _assert_loss_drops(losses: List[float], label: str, threshold: float = 0.30):
    n = len(losses)
    head = sum(losses[:max(1, n // 10)]) / max(1, n // 10)
    tail = sum(losses[-(max(1, n // 10)):]) / max(1, n // 10)
    drop = (head - tail) / (head + 1e-8)
    print(f"  [{label}] head_avg={head:.4f}  tail_avg={tail:.4f}  drop={drop*100:.1f}%")
    assert drop >= threshold, (
        f"[{label}] loss 下降不足: head={head:.4f} tail={tail:.4f} drop={drop*100:.1f}% < {threshold*100:.0f}%"
    )
    print(f"  [{label}] PASS — loss 下降 {drop*100:.1f}% >= {threshold*100:.0f}%")


# ────────────────────────────────────────────────────────────────────────────
# Part A: 合成数据端到端
# ────────────────────────────────────────────────────────────────────────────

def _make_synth_episodes(n_episodes: int = 30, vocab_size: int = 1024) -> List[TrainingEpisode]:
    """构造可学信号的合成 episode.

    设计: 同一 episode 内 event 的 value_signal 单调递增, 且最后一个 event 的
    content_ref 与前面某 event 的 event_type 相关 → 使 label token 与序列属性
    有统计关联, 让 loss 真实可学（非纯噪声）.
    """
    event_types = list(CodeEventType)
    episodes = []
    for i in range(n_episodes):
        # 每个 episode 5-8 个 event
        n_ev = 5 + (i % 4)
        ep_id = stable_id("ep", "synth", i)
        evs = []
        for j in range(n_ev):
            et = event_types[(i + j) % len(event_types)]
            # content_ref 和 episode 内的固定"目标模式"绑定, 制造可学信号
            pattern = f"ep{i % 8}_type{et.value}"
            ev = CodeEvent(
                code_event_id=stable_id("ce", ep_id, j),
                episode_id=ep_id,
                event_type=et,
                occurred_at=float(j * 10 + i),
                sequence_index=j,
                actor="synth_agent",
                target_ref=f"file_{i % 5}.rs",
                content_ref=pattern,
                uncertainty=0.1 * (n_ev - j) / n_ev,
                value_signal=float(j) / n_ev,  # 单调递增
            )
            evs.append(ev)
        ep = TrainingEpisode(
            training_episode_id=ep_id,
            repo_ref="synth://repo",
            task_source="synthetic",
            events=evs,
        )
        ep.refresh()
        episodes.append(ep)
    return episodes


def part_a():
    print("\n" + "=" * 60)
    print("Part A: 合成数据端到端训练")
    print("=" * 60)

    cfg = mini_tcm_config()
    model = TCMModel(cfg)
    loss_fn = _make_loss_fn(cfg)

    episodes = _make_synth_episodes(n_episodes=30, vocab_size=cfg.vocab_size)
    print(f"  合成 episodes: {len(episodes)} 个")

    dataset = EpisodeSequenceDataset(episodes, max_seq=cfg.event_encoder.max_event_sequence, vocab_size=cfg.vocab_size)
    print(f"  Dataset size: {len(dataset)} (过滤 < 2 event 后)")

    loader = DataLoader(dataset, batch_size=8, shuffle=True, collate_fn=collate_episode_batch, drop_last=False)

    # 快速验证 collate 输出形状
    sample_batch = next(iter(loader))
    B = sample_batch["input_ids"].shape[0]
    S = sample_batch["input_ids"].shape[1]
    print(f"  Sample batch shapes: B={B} S={S}")
    for k, v in sample_batch.items():
        if k != "labels":
            assert v.shape == (B, S), f"字段 {k} 形状 {v.shape} 不是 [{B},{S}]"
    assert sample_batch["labels"].shape == (B,), f"labels 形状 {sample_batch['labels'].shape} 不是 [{B}]"
    print("  [batch shape contract OK]")

    print("\n  开始训练 150 步 ...")
    losses = _train_loop(model, loss_fn, loader, steps=150, lr=1e-3)

    _assert_loss_drops(losses, "合成数据", threshold=0.30)
    return losses


# ────────────────────────────────────────────────────────────────────────────
# Part B: collector 真实 git 数据
# ────────────────────────────────────────────────────────────────────────────

def _git_log_episodes(repo_path: str, max_commits: int = 40) -> List[TrainingEpisode]:
    """直接用 git log 构造真实 TrainingEpisode, 每个 commit 对应一个 episode,
    commit title/diff 的前后两个 event 构成 next-event 自监督对.
    """
    result = subprocess.run(
        ["git", "log", f"--max-count={max_commits}", "--format=%H|%s|%ae|%ct"],
        cwd=repo_path, capture_output=True, text=True, check=True,
    )
    lines = [l.strip() for l in result.stdout.splitlines() if l.strip()]
    episodes = []
    for idx, line in enumerate(lines):
        parts = line.split("|", 3)
        sha = parts[0]
        title = parts[1] if len(parts) > 1 else sha[:12]
        author = parts[2] if len(parts) > 2 else "unknown"
        commit_ts = float(parts[3]) if len(parts) > 3 else float(idx)

        # 拿 diff 信息
        try:
            diff_out = subprocess.run(
                ["git", "diff-tree", "--no-commit-id", "--name-only", "-r", sha],
                cwd=repo_path, capture_output=True, text=True, check=True,
            ).stdout.strip()
        except Exception:
            diff_out = ""

        ep_id = stable_id("ep", "git", sha)
        evs = [
            CodeEvent(
                code_event_id=stable_id("ce", ep_id, "req"),
                episode_id=ep_id,
                event_type=CodeEventType.REQUIREMENT,
                occurred_at=commit_ts,
                sequence_index=0,
                actor=author,
                target_ref=sha[:16],
                content_ref=title[:200],
                value_signal=0.3,
            ),
            CodeEvent(
                code_event_id=stable_id("ce", ep_id, "diff"),
                episode_id=ep_id,
                event_type=CodeEventType.DIFF,
                occurred_at=commit_ts + 1.0,
                sequence_index=1,
                actor=author,
                target_ref=diff_out[:100],
                content_ref=f"diff:{sha[:16]}:{stable_hash(diff_out)[:16]}",
                value_signal=0.7,
            ),
        ]
        ep = TrainingEpisode(
            training_episode_id=ep_id,
            repo_ref=repo_path,
            task_source="git_log",
            events=evs,
        )
        ep.refresh()
        episodes.append(ep)
    return episodes


def part_b():
    print("\n" + "=" * 60)
    print("Part B: 真实 git commit 数据训练")
    print("=" * 60)

    repo_path = "/Users/kentlee/project"
    cfg = mini_tcm_config()
    model = TCMModel(cfg)
    loss_fn = _make_loss_fn(cfg)

    episodes = _git_log_episodes(repo_path, max_commits=40)
    print(f"  从 {repo_path} 读取 {len(episodes)} 个真实 commit episode")

    if len(episodes) < 4:
        print("  [SKIP] commit 太少, 跳过 Part B")
        return []

    dataset = EpisodeSequenceDataset(episodes, max_seq=cfg.event_encoder.max_event_sequence, vocab_size=cfg.vocab_size)
    loader = DataLoader(dataset, batch_size=4, shuffle=True, collate_fn=collate_episode_batch, drop_last=False)

    # 真实 git 数据噪声更大, 允许更多步
    steps = max(100, len(dataset) * 4)
    steps = min(steps, 200)
    print(f"  训练 {steps} 步 ...")
    losses = _train_loop(model, loss_fn, loader, steps=steps, lr=1e-3)

    _assert_loss_drops(losses, "真实git数据", threshold=0.20)  # git 数据噪声大, 门槛放宽到 20%
    return losses


# ────────────────────────────────────────────────────────────────────────────
# main
# ────────────────────────────────────────────────────────────────────────────

def main():
    print("=" * 60)
    print("T3a 训练全链路打通验证")
    print("=" * 60)

    all_passed = True
    synth_losses = []
    git_losses = []

    try:
        synth_losses = part_a()
        print("\n[Part A] PASSED")
    except AssertionError as e:
        print(f"\n[Part A] FAILED: {e}")
        all_passed = False
    except Exception as e:
        print(f"\n[Part A] ERROR: {e}")
        import traceback; traceback.print_exc()
        all_passed = False

    try:
        git_losses = part_b()
        print("\n[Part B] PASSED")
    except AssertionError as e:
        print(f"\n[Part B] FAILED: {e}")
        all_passed = False
    except Exception as e:
        print(f"\n[Part B] ERROR: {e}")
        import traceback; traceback.print_exc()
        all_passed = False

    print("\n" + "=" * 60)
    if all_passed:
        print("T3a ALL PASSED")
    else:
        print("T3a FAILED — see above")
    print("=" * 60)

    sys.exit(0 if all_passed else 1)


if __name__ == "__main__":
    main()
