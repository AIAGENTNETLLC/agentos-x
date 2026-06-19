"""
T3d: 本机 CPU 训练 + 评测 + ablation + go/no-go runner

用法（smoke 快速验证，全链路 CPU 可跑）:
    cd /Users/kentlee/project
    PYTHONPATH="产品线/AGENT X/代码" python "产品线/AGENT X/代码/agentx_tcm/scripts/train_t3d.py" --smoke

用法（默认规模，留宇上 GPU 跑）:
    PYTHONPATH="产品线/AGENT X/代码" python "产品线/AGENT X/代码/agentx_tcm/scripts/train_t3d.py"

--smoke:  ~50 episode, 3 epoch, CPU 可快速跑完
默认:     ~200 episode + git log, 更多 epoch
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from typing import List, Dict

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

import torch
from torch.optim import AdamW
from torch.utils.data import DataLoader

from agentx_tcm.config import (
    mini_tcm_config, medium_tcm_config, full_tcm_config, AutoTrainConfig, GoNoGoCriterion,
)
from agentx_tcm.model.tcm_model import TCMModel
from agentx_tcm.training.losses import TCMLoss
from agentx_tcm.training.data import (
    CodeEvent, CodeEventType, TrainingEpisode,
    stable_id, stable_hash,
)
from agentx_tcm.training.episode_dataset import EpisodeSequenceDataset, collate_episode_batch
from agentx_tcm.training.evaluator import TCMEvaluator, AblationConfig
from agentx_tcm.training.label_heuristics import fill_test_outcome_heuristic


# ─────────────────────────────────────────────────────────────────────────────
# 数据构造（复用 verify_t3a.py 范式）
# ─────────────────────────────────────────────────────────────────────────────

def _make_synth_episodes(n_episodes: int, vocab_size: int) -> List[TrainingEpisode]:
    """构造可学信号合成 episode（同 verify_t3a.py，扩容到 n_episodes）."""
    event_types = list(CodeEventType)
    episodes = []
    for i in range(n_episodes):
        n_ev = 5 + (i % 4)
        ep_id = stable_id("ep", "synth_t3d", i)
        evs = []
        for j in range(n_ev):
            et = event_types[(i + j) % len(event_types)]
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
                value_signal=float(j) / n_ev,
            )
            evs.append(ev)
        # outcome 交替 merged/failed 制造有信号的 label
        outcome = "merged" if (i % 3 != 0) else "failed"
        ep = TrainingEpisode(
            training_episode_id=ep_id,
            repo_ref="synth://repo",
            task_source="synthetic",
            events=evs,
            outcome=outcome,
        )
        ep.refresh()
        episodes.append(ep)
    return episodes


def _git_log_episodes(repo_path: str, max_commits: int = 40) -> List[TrainingEpisode]:
    """从 git log 构造 TrainingEpisode（同 verify_t3a.py）."""
    try:
        result = subprocess.run(
            ["git", "log", f"--max-count={max_commits}", "--format=%H|%s|%ae|%ct"],
            cwd=repo_path, capture_output=True, text=True, check=True,
        )
    except Exception:
        return []
    lines = [l.strip() for l in result.stdout.splitlines() if l.strip()]
    episodes = []
    for idx, line in enumerate(lines):
        parts = line.split("|", 3)
        sha = parts[0]
        title = parts[1] if len(parts) > 1 else sha[:12]
        author = parts[2] if len(parts) > 2 else "unknown"
        commit_ts = float(parts[3]) if len(parts) > 3 else float(idx)

        try:
            diff_out = subprocess.run(
                ["git", "diff-tree", "--no-commit-id", "--name-only", "-r", sha],
                cwd=repo_path, capture_output=True, text=True, check=True,
            ).stdout.strip()
        except Exception:
            diff_out = ""

        ep_id = stable_id("ep", "git_t3d", sha)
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


# ─────────────────────────────────────────────────────────────────────────────
# 训练循环（裸调范式，不用 AutoTrainPipeline/TCMTrainer）
# ─────────────────────────────────────────────────────────────────────────────

def _make_loss_fn(cfg) -> TCMLoss:
    return TCMLoss(
        config=cfg.loss_weights,
        state_dim=cfg.state_constructor.state_dim,
        prediction_dim=cfg.prediction.prediction_dim,
        memory_dim=cfg.memory_field.memory_dim,
        attribution_dim=cfg.feedback.attribution_dim,
        vocab_size=cfg.vocab_size,
        event_dim=cfg.event_encoder.event_dim,  # P2-2: ValueSignalLoss 需要 event_dim
    )


def train_epochs(
    model: TCMModel,
    loss_fn: TCMLoss,
    loader: DataLoader,
    n_epochs: int,
    lr: float = 1e-3,
    device: str = "cpu",
) -> List[float]:
    """裸调训练，按 epoch 跑，返回每步 loss 列表."""
    optimizer = AdamW(model.parameters(), lr=lr)
    model.train()
    all_losses: List[float] = []
    global_step = 0

    for epoch in range(n_epochs):
        epoch_losses = []
        for batch in loader:
            # P2-2: label_tokens 现在要流入 loss, 不再 drop
            # value_signal 在 model_inputs 里供 forward 使用, 同时也作为 loss target
            batch = {k: v.to(device) for k, v in batch.items()}
            # 分离 loss targets（test_outcome_label 等）和 model inputs
            loss_target_keys = {
                "labels", "test_outcome_label", "target_event", "target_state",
                "error_location_label", "target_memory", "memory_relevance",
                "order_labels", "actual_causality", "actual_correctness",
                "action_label", "advantage", "quality_label", "reference_state",
                "behavior_mask", "maintenance_risk_label",
                # P2-2 新增: 细粒度多 token 监督 label + 价值信号监督 label
                "label_tokens",    # [B, 4] next-event 前 4 个 BPE token
                "value_signal",    # [B, S] 价值信号 (兼 model_input 和 loss_target)
                # P4-2 新增: event_type_ids 双侧传入（model_input + loss_target，供 retrieval 判正负）
                # 注意: event_type_ids 是 model_input，不能从 model_inputs 中移除
                # 此处加入 loss_target_keys 只是为了同时作为 loss_target 传给 TCMLoss
            }
            # 特殊处理: event_type_ids 同时是 model_input，不能从 model_inputs 中移除
            # model_inputs 已通过 "not in loss_target_keys" 过滤，event_type_ids 在 loss_target_keys 里
            # 所以需要手动加回 model_inputs
            # (value_signal 同理，下面已有处理；event_type_ids 类似)
            model_inputs = {k: v for k, v in batch.items() if k not in loss_target_keys}
            loss_targets = {k: v for k, v in batch.items() if k in loss_target_keys}
            # value_signal 同时也是 model input (forward 契约里有此字段), 故双侧传入
            if "value_signal" in batch:
                model_inputs["value_signal"] = batch["value_signal"]
            # P4-2: event_type_ids 同时是 model input，双侧传入
            if "event_type_ids" in batch:
                model_inputs["event_type_ids"] = batch["event_type_ids"]

            optimizer.zero_grad()
            out = model(**model_inputs, labels=loss_targets.get("labels"))
            loss_dict = loss_fn(out, **loss_targets)
            total = loss_dict["total"]
            total.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            optimizer.step()

            loss_val = total.item()
            epoch_losses.append(loss_val)
            all_losses.append(loss_val)
            global_step += 1

        avg_epoch = sum(epoch_losses) / max(len(epoch_losses), 1)
        print(f"  [train] epoch={epoch + 1}/{n_epochs}  steps={len(epoch_losses)}  avg_loss={avg_epoch:.4f}")

    return all_losses


# ─────────────────────────────────────────────────────────────────────────────
# main
# ─────────────────────────────────────────────────────────────────────────────

def main():
    parser = argparse.ArgumentParser(description="T3d: TCM 训练 + 评测 + ablation + go/no-go")
    parser.add_argument("--smoke", action="store_true", help="smoke 模式: 小规模快速验证全链路")
    parser.add_argument("--data-jsonl", type=str, default=None,
                        help="P2-3 真实数据 jsonl 路径(prep_p2_data.py 生成); 给定则替代合成+git数据")
    parser.add_argument("--model-size", type=str, default="mini", choices=["mini", "medium", "full"],
                        help="模型规模: mini(6M) / medium(42M) / full(183M·原版架构hidden2048/layers12)")
    args = parser.parse_args()

    smoke = args.smoke
    print("=" * 64)
    print(f"T3d runner  mode={'smoke' if smoke else 'default'}")
    print("=" * 64)

    cfg = {"full": full_tcm_config, "medium": medium_tcm_config}.get(args.model_size, mini_tcm_config)()
    device = "cuda" if torch.cuda.is_available() else "cpu"
    print(f"[device] {device}" + (f" ({torch.cuda.get_device_name(0)})" if device == "cuda" else ""))
    model = TCMModel(cfg).to(device)
    loss_fn = _make_loss_fn(cfg).to(device)  # P2-2: loss 头含可学参数(proj/value), 必须上 device

    # ── 1. 数据准备 ──────────────────────────────────────────────────────────
    if smoke:
        n_synth = 50
        n_epochs = 3
        git_max = 0
    else:
        n_synth = 160
        n_epochs = 8
        git_max = 40

    if args.data_jsonl:
        from agentx_tcm.training.store_adapter import load_episodes_from_jsonl
        print(f"\n[data] 从真实数据 jsonl 加载: {args.data_jsonl}")
        episodes = load_episodes_from_jsonl(args.data_jsonl)
        print(f"[data] 真实 episode 加载: {len(episodes)} 个")
        if not episodes:
            print("[data] jsonl 为空, 回退合成数据")
            episodes = _make_synth_episodes(n_synth, cfg.vocab_size)
    else:
        print(f"\n[data] 构造合成 episode: {n_synth} 个")
        episodes = _make_synth_episodes(n_synth, cfg.vocab_size)
        if git_max > 0:
            print(f"[data] 读取 git log episode: max={git_max}")
            repo_root = os.path.abspath(os.path.join(_CODE_PARENT, "..", "..", ".."))
            git_eps = _git_log_episodes(repo_root, max_commits=git_max)
            print(f"[data] git log 取到 {len(git_eps)} 个 episode")
            episodes += git_eps

    print(f"[data] 填充 test_outcome_label（启发式·T3c-v1）")
    fill_test_outcome_heuristic(episodes)

    # 80/20 split
    n_total = len(episodes)
    n_train = max(1, int(n_total * 0.8))
    train_eps = episodes[:n_train]
    eval_eps = episodes[n_train:] or episodes[:max(1, n_total // 5)]
    print(f"[data] total={n_total}  train={len(train_eps)}  eval={len(eval_eps)}")

    train_ds = EpisodeSequenceDataset(train_eps, max_seq=cfg.event_encoder.max_event_sequence, vocab_size=cfg.vocab_size)
    eval_ds = EpisodeSequenceDataset(eval_eps, max_seq=cfg.event_encoder.max_event_sequence, vocab_size=cfg.vocab_size)

    # 验证 test_outcome_label 流通
    sample = train_ds[0]
    assert "test_outcome_label" in sample, "test_outcome_label 未出现在 dataset 样本中"
    assert isinstance(sample["test_outcome_label"], torch.Tensor), "test_outcome_label 类型错误"
    assert sample["test_outcome_label"].shape == torch.Size([]), f"test_outcome_label 应为标量[], 实际 {sample['test_outcome_label'].shape}"
    print(f"[verify] batch 含 test_outcome_label: shape={sample['test_outcome_label'].shape}  val={sample['test_outcome_label'].item():.1f}")

    batch_size = 8 if not smoke else 8
    train_dl = DataLoader(train_ds, batch_size=batch_size, shuffle=True, collate_fn=collate_episode_batch, drop_last=False)
    # P4-2: eval_dl shuffle=True — 避免真实数据 event_type 趋同致 retrieval=0 的 eval artifact
    eval_dl = DataLoader(eval_ds, batch_size=batch_size, shuffle=True, collate_fn=collate_episode_batch, drop_last=False)

    # 验证 collate 后 test_outcome_label 形状
    sample_batch = next(iter(train_dl))
    if "test_outcome_label" in sample_batch:
        B = sample_batch["input_ids"].shape[0]
        assert sample_batch["test_outcome_label"].shape == torch.Size([B]), \
            f"collate 后 test_outcome_label 形状应为 [{B}], 实际 {sample_batch['test_outcome_label'].shape}"
        print(f"[verify] collate batch test_outcome_label: shape={sample_batch['test_outcome_label'].shape}  OK")
    else:
        print("[verify] collate batch: test_outcome_label 未出现 (可能 eval_ds 无 label 的 episode)")

    # ── 2. 训练 ──────────────────────────────────────────────────────────────
    print(f"\n[train] 开始训练: {n_epochs} epoch  lr=1e-3  batch={batch_size}")
    t0 = time.time()
    all_losses = train_epochs(model, loss_fn, train_dl, n_epochs=n_epochs, lr=1e-3, device=device)
    elapsed_train = time.time() - t0
    print(f"[train] 完成  total_steps={len(all_losses)}  elapsed={elapsed_train:.1f}s")

    # loss 下降验证
    n = len(all_losses)
    head_n = max(1, n // 5)
    tail_n = max(1, n // 5)
    head_avg = sum(all_losses[:head_n]) / head_n
    tail_avg = sum(all_losses[-tail_n:]) / tail_n
    drop_pct = (head_avg - tail_avg) / (head_avg + 1e-8) * 100
    print(f"[train] head_avg={head_avg:.4f}  tail_avg={tail_avg:.4f}  drop={drop_pct:.1f}%")

    # ── 3. 评测（TCMEvaluator.evaluate·直接吃 dict batch）──────────────────
    print(f"\n[eval] 使用 TCMEvaluator 评测 eval_dl ...")
    auto_train_cfg = AutoTrainConfig(
        go_no_go_criteria=(
            GoNoGoCriterion(metric_name="total", threshold=10.0, comparison="lte"),
        )
    )
    evaluator = TCMEvaluator(cfg, auto_train_cfg, device=device)
    eval_result = evaluator.evaluate(model, loss_fn, eval_dl, checkpoint_id="t3d_smoke")

    print(f"[eval] metrics: { {k: round(v, 4) for k, v in eval_result.metrics.items()} }")
    print(f"[eval] go_no_go: {eval_result.go_no_go_status.value}")
    if eval_result.failure_cases:
        print(f"[eval] failure_cases ({len(eval_result.failure_cases)}): {eval_result.failure_cases[:3]}")

    # ── 4. Ablation ──────────────────────────────────────────────────────────
    print(f"\n[ablation] 运行 ablation: no_memory / no_prediction / no_temporal ...")
    ablation_configs = [
        AblationConfig("no_memory", disable_memory=True),
        AblationConfig("no_prediction", disable_prediction=True),
        AblationConfig("no_temporal", disable_temporal_dynamics=True),
    ]
    ablation_results = evaluator.run_ablation(model, loss_fn, eval_dl, ablation_configs, checkpoint_id="t3d_smoke")

    print(f"\n{'组件':20s}  {'total_loss':>12s}  {'vs_baseline':>12s}  {'贡献'}:")
    baseline_total = ablation_results["baseline"].metrics.get("total", 0.0)
    for name, res in ablation_results.items():
        m_total = res.metrics.get("total", 0.0)
        delta = m_total - baseline_total
        direction = "变差(有贡献)" if delta > 0.01 else ("变好" if delta < -0.01 else "基本不变")
        print(f"  {name:20s}  {m_total:>12.4f}  {delta:>+12.4f}  {direction}")

    # ── 5. go/no-go ───────────────────────────────────────────────────────────
    print(f"\n[go_no_go] 最终裁定: {eval_result.go_no_go_status.value.upper()}")
    if eval_result.go_no_go_status.value == "go":
        verdict = "GO"
    elif eval_result.go_no_go_status.value == "conditional":
        verdict = "CONDITIONAL"
    else:
        verdict = "NO_GO"
    print(f"[go_no_go] eval total_loss={baseline_total:.4f}  criterion: lte 10.0  => {verdict}")

    # ── 6. JSON 报告 ──────────────────────────────────────────────────────────
    report = {
        "mode": "smoke" if smoke else "default",
        "train": {
            "n_episodes": n_total,
            "train_split": len(train_eps),
            "eval_split": len(eval_eps),
            "n_epochs": n_epochs,
            "total_steps": len(all_losses),
            "head_avg_loss": round(head_avg, 4),
            "tail_avg_loss": round(tail_avg, 4),
            "drop_pct": round(drop_pct, 2),
            "elapsed_seconds": round(elapsed_train, 2),
        },
        "eval": {
            "metrics": {k: round(v, 4) for k, v in eval_result.metrics.items()},
            "go_no_go": eval_result.go_no_go_status.value,
            "failure_cases_count": len(eval_result.failure_cases),
        },
        "ablation": {
            name: {
                "total_loss": round(res.metrics.get("total", 0.0), 4),
                "delta_vs_baseline": round(res.metrics.get("total", 0.0) - baseline_total, 4),
            }
            for name, res in ablation_results.items()
        },
        "verdict": verdict,
    }
    report_path = "/tmp/t3d_report.json"
    with open(report_path, "w") as f:
        json.dump(report, f, indent=2, ensure_ascii=False)
    print(f"\n[report] 写入 {report_path}")

    # ── 7. 总结 ────────────────────────────────────────────────────────────────
    print("\n" + "=" * 64)
    print(f"T3d DONE  loss_drop={drop_pct:.1f}%  eval_total={baseline_total:.4f}  verdict={verdict}")
    print("=" * 64)

    sys.exit(0)


if __name__ == "__main__":
    main()
