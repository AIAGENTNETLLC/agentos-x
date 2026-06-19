"""
T3b 验证脚本 — agent 真实交互经验 → 训练料通路

流程:
  1. 用 MemoryStore(tempfile) 写合成 agent 交互经验 (>=8 episode, 每 episode 3-8 条)
  2. store_to_episodes(store) → List[TrainingEpisode]
  3. EpisodeSequenceDataset → DataLoader → TCMModel + TCMLoss → AdamW 训 ~150 步
  4. 断言:
     ① event_type 映射无 KeyError
     ② 切出的 episode 数 == 写入的 episode 数
     ③ 末段 loss 比首段下降 >= 30%
     ④ 抽查一条 record 经 adapter 后 CodeEvent 字段与原 record 一致

用法:
    cd /Users/kentlee/project
    PYTHONPATH="产品线/AGENT X/代码" python "产品线/AGENT X/代码/agentx_tcm/scripts/verify_t3b.py"
"""
import sys
import os

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))  # 产品线/AGENT X/代码/
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

import tempfile
import time as time_mod
from typing import List

import torch
from torch.optim import AdamW
from torch.utils.data import DataLoader

from agentx_tcm.config import CodeEventType, mini_tcm_config
from agentx_tcm.memory.store import MemoryStore
from agentx_tcm.model.tcm_model import TCMModel
from agentx_tcm.training.data import TrainingEpisode
from agentx_tcm.training.episode_dataset import EpisodeSequenceDataset, collate_episode_batch
from agentx_tcm.training.losses import TCMLoss
from agentx_tcm.training.store_adapter import store_to_episodes


# ────────────────────────────────────────────────────────────────────────────
# 合成数据写入
# ────────────────────────────────────────────────────────────────────────────

# 使用 5 种 event_type 混合, 制造可学信号
_EPISODE_EVENT_TYPES = [
    "USER_FEEDBACK",
    "OBSERVATION",
    "DIFF",
    "COMMAND",
    "TEST",
]

# 每个 episode 的事件数 (循环取)
_EPISODE_LENGTHS = [3, 5, 4, 6, 3, 7, 4, 8, 3, 5, 6, 4]


def _write_synthetic_episodes(store: MemoryStore, n_episodes: int = 10) -> int:
    """向 store 写入 n_episodes 个合成 episode, 返回实际写入 episode 数.

    设计可学信号:
    - 同 episode 内 content 绑定"ep{i}_slot{j}"模式, 末 event 与序列有统计关联
    - value_signal 在 episode 内单调递增
    - sequence_index 每 episode 从 0 递增, 新 episode 回到 0 触发切分
    """
    base_ts = 1_700_000_000.0
    for i in range(n_episodes):
        n_ev = _EPISODE_LENGTHS[i % len(_EPISODE_LENGTHS)]
        # 让 episode 内的 content 带有固定模式绑定 (制造统计关联)
        pattern_key = f"pat{i % 4}"
        for j in range(n_ev):
            et_name = _EPISODE_EVENT_TYPES[(i * 3 + j) % len(_EPISODE_EVENT_TYPES)]
            # 最后一个 event 的 content 与 pattern_key 强绑定 → 可学信号
            if j == n_ev - 1:
                content = f"[{pattern_key}] final_result type={et_name} ep={i}"
            else:
                content = f"[{pattern_key}] step={j} type={et_name} ep={i} detail=work_{j % 3}"
            store.append(
                event_type=et_name,
                occurred_at=base_ts + i * 1000.0 + j * 10.0,
                sequence_index=j,
                actor=f"agent_{i % 3}",
                target_ref=f"file_{i % 5}.rs",
                content=content,
                uncertainty=0.1 * (n_ev - j) / n_ev,
                value_signal=float(j + 1) / n_ev,  # 单调递增
            )
    return n_episodes


# ────────────────────────────────────────────────────────────────────────────
# 训练工具 (照抄 verify_t3a.py)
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
    head = sum(losses[: max(1, n // 10)]) / max(1, n // 10)
    tail = sum(losses[-(max(1, n // 10)) :]) / max(1, n // 10)
    drop = (head - tail) / (head + 1e-8)
    print(f"  [{label}] head_avg={head:.4f}  tail_avg={tail:.4f}  drop={drop*100:.1f}%")
    assert drop >= threshold, (
        f"[{label}] loss 下降不足: head={head:.4f} tail={tail:.4f} drop={drop*100:.1f}% < {threshold*100:.0f}%"
    )
    print(f"  [{label}] PASS — loss 下降 {drop*100:.1f}% >= {threshold*100:.0f}%")


# ────────────────────────────────────────────────────────────────────────────
# main
# ────────────────────────────────────────────────────────────────────────────

def main():
    print("=" * 60)
    print("T3b 验证: agent 交互经验 → 训练料通路")
    print("=" * 60)

    all_passed = True
    losses_recorded: List[float] = []

    # ── 1. 写合成 episode 到临时 store ──────────────────────────────────────
    with tempfile.NamedTemporaryFile(suffix=".jsonl", delete=False) as f:
        store_path = f.name

    store = MemoryStore(store_path)
    N_EPISODES = 10  # >= 8
    n_written = _write_synthetic_episodes(store, n_episodes=N_EPISODES)
    all_records = store.read_all()
    print(f"\n[1] MemoryStore 写入 {n_written} 个 episode, 共 {len(all_records)} 条 record")

    # ── 2. 断言 ① event_type 映射无 KeyError ─────────────────────────────
    print("\n[2] 检查 event_type 映射 (断言 ①)")
    try:
        episodes = store_to_episodes(store)
        # 逐个 event 确认枚举正确
        for ep in episodes:
            for ev in ep.events:
                assert isinstance(ev.event_type, CodeEventType), (
                    f"event_type 不是 CodeEventType 枚举: {ev.event_type!r}"
                )
        print(f"  event_type 映射 OK — 共 {sum(len(ep.events) for ep in episodes)} 个 CodeEvent")
        mapping_ok = True
    except KeyError as e:
        print(f"  FAIL: event_type KeyError {e}")
        all_passed = False
        mapping_ok = False

    # ── 3. 断言 ② 切出 episode 数 == 写入 episode 数 ────────────────────
    print("\n[3] 检查 episode 切分 (断言 ②)")
    n_episodes_out = len(episodes)
    print(f"  写入 episode 数: {N_EPISODES}, 切出 episode 数: {n_episodes_out}")
    try:
        assert n_episodes_out == N_EPISODES, (
            f"episode 数不符: 写入 {N_EPISODES} 切出 {n_episodes_out}"
        )
        print(f"  PASS — episode 切分正确, 共 {n_episodes_out} 个 episode")
        # 打印各 episode 的 event 数
        for ep in episodes:
            print(f"    {ep.training_episode_id}: {len(ep.events)} events")
    except AssertionError as e:
        print(f"  FAIL: {e}")
        all_passed = False

    # ── 4. 断言 ④ 抽查 record → CodeEvent 字段一致性 ────────────────────
    print("\n[4] 字段一致性抽查 (断言 ④)")
    try:
        # 取第一条 record 和对应的 CodeEvent
        sample_record = all_records[0]
        # 第一条 record 在第一个 episode 的第一个 event
        sample_ev = episodes[0].events[0]
        assert sample_ev.code_event_id == f"ev-{sample_record['event_id']}", (
            f"code_event_id 不符: {sample_ev.code_event_id} vs ev-{sample_record['event_id']}"
        )
        assert sample_ev.event_type == CodeEventType[sample_record["event_type"]], (
            f"event_type 不符: {sample_ev.event_type} vs {sample_record['event_type']}"
        )
        assert sample_ev.content_ref == sample_record["content"], (
            f"content_ref 不符: {sample_ev.content_ref!r} vs {sample_record['content']!r}"
        )
        assert sample_ev.actor == sample_record["actor"], (
            f"actor 不符: {sample_ev.actor} vs {sample_record['actor']}"
        )
        assert sample_ev.sequence_index == sample_record["sequence_index"], (
            f"sequence_index 不符: {sample_ev.sequence_index} vs {sample_record['sequence_index']}"
        )
        print(f"  PASS — 抽查 record[0]: event_type={sample_ev.event_type.name} "
              f"content_ref={sample_ev.content_ref[:40]!r}")
        print(f"  content_hash 已自动计算: {sample_ev.content_hash[:16]}...")
    except AssertionError as e:
        print(f"  FAIL: {e}")
        all_passed = False

    # ── 5. 端到端训练 + 断言 ③ loss 下降 ────────────────────────────────
    print("\n[5] 端到端训练 (断言 ③)")
    try:
        cfg = mini_tcm_config()
        model = TCMModel(cfg)
        loss_fn = _make_loss_fn(cfg)

        # 过滤 < 2 event 的 episode
        valid_episodes = [ep for ep in episodes if len(ep.events) >= 2]
        print(f"  有效 episode (>=2 events): {len(valid_episodes)} / {len(episodes)}")

        dataset = EpisodeSequenceDataset(
            valid_episodes,
            max_seq=cfg.event_encoder.max_event_sequence,
            vocab_size=cfg.vocab_size,
        )
        print(f"  Dataset size: {len(dataset)}")

        loader = DataLoader(
            dataset,
            batch_size=4,
            shuffle=True,
            collate_fn=collate_episode_batch,
            drop_last=False,
        )

        print("\n  开始训练 150 步 ...")
        losses_recorded = _train_loop(model, loss_fn, loader, steps=150, lr=1e-3)
        _assert_loss_drops(losses_recorded, "agent经验训练", threshold=0.30)

    except AssertionError as e:
        print(f"\n[5] FAIL: {e}")
        all_passed = False
    except Exception as e:
        import traceback
        print(f"\n[5] ERROR: {e}")
        traceback.print_exc()
        all_passed = False

    # ── 汇总 ─────────────────────────────────────────────────────────────
    print("\n" + "=" * 60)
    # 打印 loss 曲线摘要
    if losses_recorded:
        n = len(losses_recorded)
        step_size = max(1, n // 10)
        print("Loss 曲线摘要 (每~15步):")
        for i in range(0, n, step_size):
            seg = losses_recorded[i : i + step_size]
            avg = sum(seg) / len(seg)
            print(f"  steps {i:3d}-{min(i+step_size-1, n-1):3d}: avg_loss={avg:.4f}")
        head = sum(losses_recorded[: max(1, n // 10)]) / max(1, n // 10)
        tail = sum(losses_recorded[-(max(1, n // 10)) :]) / max(1, n // 10)
        print(f"  首段均值={head:.4f}, 末段均值={tail:.4f}, 下降={(head-tail)/(head+1e-8)*100:.1f}%")

    if all_passed:
        print("\nT3b ALL PASSED")
    else:
        print("\nT3b FAILED — see above")
    print("=" * 60)

    # 清理临时文件
    try:
        os.unlink(store_path)
    except Exception:
        pass

    sys.exit(0 if all_passed else 1)


if __name__ == "__main__":
    main()
