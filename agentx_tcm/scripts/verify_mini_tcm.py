"""
Mini-TCM 验证脚本 — T1 smoke：forward + tiny train

用法（在 project-agentx worktree 根下）：
    source .venv-tcm/bin/activate
    python "产品线/AGENT X/代码/agentx_tcm/scripts/verify_mini_tcm.py"
"""
import sys
import os

# 路径设置：脚本在 agentx_tcm/scripts/，包在 agentx_tcm/，把包的父目录（代码/）加入 path
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))  # 产品线/AGENT X/代码/
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

import torch
from torch.optim import AdamW


def _ensure_packages_registered():
    """目录已改名为 agentx_tcm（合法包名），直接 import 即可，无需 importlib hack。"""
    pass  # sys.path 已设置，后续 import 直接生效


def main():
    print("=" * 60)
    print("Mini-TCM T1 Smoke：forward + tiny train")
    print("=" * 60)

    # ── 加载包 ──────────────────────────────────────────────────
    _ensure_packages_registered()

    from agentx_tcm.config import mini_tcm_config, TCMConfig
    from agentx_tcm.model.tcm_model import TCMModel
    from agentx_tcm.training.losses import TCMLoss

    # ── 实例化 Mini-TCM ─────────────────────────────────────────
    cfg = mini_tcm_config()
    print(f"\n[Config] vocab_size={cfg.vocab_size} hidden_size={cfg.hidden_size} "
          f"num_layers={cfg.num_layers} max_seq={cfg.max_sequence_length}")
    print(f"         event_dim={cfg.event_encoder.event_dim} "
          f"state_dim={cfg.state_constructor.state_dim} "
          f"memory_dim={cfg.memory_field.memory_dim} "
          f"prediction_dim={cfg.prediction.prediction_dim}")

    model = TCMModel(cfg)
    model.eval()

    n_params = sum(p.numel() for p in model.parameters())
    print(f"\n[Model] Total params: {n_params:,} ({n_params/1e6:.2f}M)")

    # ── PART 1: Forward ─────────────────────────────────────────
    print("\n── PART 1: Forward ──")
    BATCH = 2
    SEQ = 8  # 短序列·CPU 快

    with torch.no_grad():
        out = model(
            input_ids=torch.randint(0, cfg.vocab_size, (BATCH, SEQ)),
            wall_clock=torch.rand(BATCH, SEQ),
            relative_time=torch.rand(BATCH, SEQ),
            duration=torch.rand(BATCH, SEQ).abs() + 0.01,
            periodicity=torch.rand(BATCH, SEQ),
            uncertainty=torch.rand(BATCH, SEQ),
            value_signal=torch.rand(BATCH, SEQ),
            event_type_ids=torch.randint(0, 11, (BATCH, SEQ)),
        )

    print(f"  logits:           {tuple(out['logits'].shape)}")
    print(f"  event_repr:       {tuple(out['event_repr'].shape)}")
    print(f"  current_state:    {tuple(out['current_state'].shape)}")
    print(f"  activated_memory: {tuple(out['activated_memory'].shape)}")
    print(f"  dynamics_hidden:  {type(out['dynamics_hidden']).__name__} "
          f"{tuple(out['dynamics_hidden'].shape) if isinstance(out['dynamics_hidden'], torch.Tensor) else '(non-tensor)'}")
    print(f"  action_logits:    {tuple(out['action_logits'].shape)}")
    print(f"  prediction_repr:  {tuple(out['prediction_repr'].shape)}")
    print(f"  confidence:       {tuple(out['confidence'].shape)}")
    print(f"  All output keys:  {sorted(out.keys())}")
    print("  [FORWARD OK]")

    # ── PART 2: Tiny Train ──────────────────────────────────────
    print("\n── PART 2: Tiny Train (1 step) ──")
    model.train()
    optimizer = AdamW(model.parameters(), lr=1e-4)

    loss_fn = TCMLoss(
        config=cfg.loss_weights,
        state_dim=cfg.state_constructor.state_dim,
        prediction_dim=cfg.prediction.prediction_dim,
        memory_dim=cfg.memory_field.memory_dim,
        attribution_dim=cfg.feedback.attribution_dim,
        vocab_size=cfg.vocab_size,
    )

    # dummy batch（只用 language modeling loss·最简单的 labels）
    # logits 输出形状 (B, vocab_size)：模型把序列折叠成单步后预测下一个 token，
    # 所以 labels 用 (B,) — 每个 batch 预测一个目标 token。
    input_ids = torch.randint(0, cfg.vocab_size, (BATCH, SEQ))
    labels = torch.randint(0, cfg.vocab_size, (BATCH,))

    optimizer.zero_grad()
    train_out = model(
        input_ids=input_ids,
        wall_clock=torch.rand(BATCH, SEQ),
        relative_time=torch.rand(BATCH, SEQ),
        duration=torch.rand(BATCH, SEQ).abs() + 0.01,
        periodicity=torch.rand(BATCH, SEQ),
        uncertainty=torch.rand(BATCH, SEQ),
        value_signal=torch.rand(BATCH, SEQ),
        event_type_ids=torch.randint(0, 11, (BATCH, SEQ)),
        labels=labels,
    )

    losses = loss_fn(train_out, labels=labels)
    total_loss = losses["total"]
    total_loss.backward()
    optimizer.step()

    print(f"  loss breakdown: { {k: round(v.item() if isinstance(v, torch.Tensor) else v, 4) for k, v in losses.items()} }")
    print(f"  total_loss: {total_loss.item():.6f}")
    print("  [TRAIN STEP OK]")

    print("\n" + "=" * 60)
    print("T1 Smoke PASSED — forward OK, tiny train OK")
    print("=" * 60)


if __name__ == "__main__":
    main()
