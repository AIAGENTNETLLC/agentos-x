"""
baseline_transformer.py — 朴素 Transformer·严格同口径对照 TCM 183M

决定性实验：判断 TCM multi_slot_acc≈0 / language_modeling 卡 6.5–6.9 是
  (A) 任务本身太难（数据信号不足·全部模型都难）
  (B) TCM 架构学习效率极低

对照组设置：
  - 同数据：直接 import 复用 episode_dataset / store_adapter，BPE tokenizer 完全相同
  - 同任务：next-event 预测 (language_modeling + multi_slot)
  - 同指标：language_modeling CE loss / multi_slot_acc (exact-match) / slot0_acc
  - 同规模：参数 ≈ 183M
  - 同训练超参：8 epoch / lr 1e-3 / batch 8 / AdamW

架构：
  input_ids [B, S, T_EVENT=64]
    → token_embedding(vocab=8192, d_model)
    → intra-event mean pool over T → [B, S, d_model]
    → nn.TransformerEncoder(d_model, nhead, num_layers, dim_ff)
    → 取序列末位 [B, d_model]
    → lm_head Linear(d_model → 8192)         ← language_modeling CE
    → multi_slot_head Linear(d_model → 4×8192) ← multi_slot CE per slot

参数量计算（d_model=960 / nhead=16 / layers=12 / dim_ff=3840）：
  token_embedding:  8192 × 960             =  7,864,320
  TransformerEncoder 单层:
    self-attn QKV: 3 × (960×960 + 960)    ≈  2,769,600
    self-attn out:    960×960 + 960        ≈    923,520
    FF layer1:        960×3840 + 3840      ≈  3,690,240
    FF layer2:        3840×960 + 960       ≈  3,687,360
    LayerNorm ×2:     2 × 2×960            ≈      3,840
    单层合计 ≈ 11,074,560
  12 层: 12 × 11,074,560 ≈ 132,894,720
  lm_head:          960 × 8192 + 8192      ≈  7,872,512
  multi_slot_head:  960 × (4×8192) + (4×8192) = 31,490,048
  总计 ≈ 180,121,600 ≈ 180M（≈183M·运行时打印实际 param_count 对比）

用法（宇 ~/tcm-env）：
  cd ~/project  # 或代码根
  source ~/tcm-env/bin/activate
  PYTHONPATH="产品线/AGENT X/代码" python \\
    "产品线/AGENT X/代码/agentx_tcm/scripts/baseline_transformer.py" \\
    --data-jsonl /tmp/tcm_claude_sessions.jsonl
"""
from __future__ import annotations

import argparse
import math
import os
import sys
import time
from typing import List, Dict

# ── sys.path 自动设置（脚本直接运行时无需手动 export PYTHONPATH）
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

import torch
import torch.nn as nn
from torch.optim import AdamW
from torch.utils.data import DataLoader

# ── 严格复用 TCM 同口径数据/tokenizer 管道 ──────────────────────────────────
from agentx_tcm.training.episode_dataset import (
    EpisodeSequenceDataset,
    collate_episode_batch,
    T_EVENT,  # = 64，每个 event 的 BPE token 序列长度
)
from agentx_tcm.training.store_adapter import load_episodes_from_jsonl


# ─────────────────────────────────────────────────────────────────────────────
# 朴素 Transformer 模型
# ─────────────────────────────────────────────────────────────────────────────

class BaselineTransformer(nn.Module):
    """朴素 Transformer·同口径对照 TCM 183M。

    输入：input_ids [B, S, T_EVENT=64]（BPE token 序列·pad_id=0·与 TCM 完全相同）
    输出：lm_logits [B, vocab_size] + multi_slot_logits [B, 4, vocab_size]
    """

    def __init__(
        self,
        vocab_size: int = 8192,
        d_model: int = 1024,
        nhead: int = 16,
        num_layers: int = 12,
        dim_ff: int = 4096,
        dropout: float = 0.1,
        max_seq: int = 64,
        t_event: int = T_EVENT,  # = 64
    ):
        super().__init__()
        self.vocab_size = vocab_size
        self.d_model = d_model
        self.t_event = t_event
        self.max_seq = max_seq

        # 1. Token embedding：vocab → d_model
        #    与 TCM 同词表 (8192)，BPE tokenizer 完全共享
        self.token_embedding = nn.Embedding(vocab_size, d_model, padding_idx=0)

        # 2. 序列位置编码（sinusoidal·不学·简洁基线）
        #    对 S（event 序列）维度编码
        self.register_buffer(
            "pos_encoding",
            self._build_sinusoidal(max_seq, d_model),  # [max_seq, d_model]
        )

        # 3. 标准 nn.TransformerEncoder
        encoder_layer = nn.TransformerEncoderLayer(
            d_model=d_model,
            nhead=nhead,
            dim_feedforward=dim_ff,
            dropout=dropout,
            batch_first=True,  # [B, S, d_model]
            norm_first=True,   # Pre-LN，训练更稳定
        )
        self.transformer = nn.TransformerEncoder(
            encoder_layer,
            num_layers=num_layers,
        )

        # 4. 输出头
        #    ① language_modeling：预测 labels[B]（next-event BPE 首 token）
        self.lm_head = nn.Linear(d_model, vocab_size, bias=True)
        #    ② multi_slot：预测 label_tokens[B, 4]（next-event content 前 4 个 BPE token）
        #       展开为 [B, 4*vocab_size] → reshape [B, 4, vocab_size]
        self.multi_slot_head = nn.Linear(d_model, 4 * vocab_size, bias=True)

        # 权重初始化
        self._init_weights()

    @staticmethod
    def _build_sinusoidal(max_len: int, d_model: int) -> torch.Tensor:
        """标准 sinusoidal 位置编码 [max_len, d_model]。"""
        pe = torch.zeros(max_len, d_model)
        position = torch.arange(0, max_len, dtype=torch.float).unsqueeze(1)
        div_term = torch.exp(
            torch.arange(0, d_model, 2, dtype=torch.float) * (-math.log(10000.0) / d_model)
        )
        pe[:, 0::2] = torch.sin(position * div_term)
        pe[:, 1::2] = torch.cos(position * div_term[:d_model // 2])
        return pe  # [max_len, d_model]

    def _init_weights(self):
        """简洁 Xavier 初始化·与 TCM 不绑定。"""
        for module in self.modules():
            if isinstance(module, nn.Linear):
                nn.init.xavier_uniform_(module.weight)
                if module.bias is not None:
                    nn.init.zeros_(module.bias)
            elif isinstance(module, nn.Embedding):
                nn.init.normal_(module.weight, mean=0.0, std=0.02)
                if module.padding_idx is not None:
                    module.weight.data[module.padding_idx].zero_()

    def forward(
        self,
        input_ids: torch.Tensor,   # [B, S, T_EVENT]
        **kwargs,                   # 忽略 TCM 专属字段（wall_clock/event_type_ids 等）
    ) -> Dict[str, torch.Tensor]:
        """
        Args:
            input_ids: [B, S, T_EVENT=64]  BPE token 序列（pad=0）
            **kwargs:  忽略（wall_clock / relative_time / event_type_ids 等 TCM 专属字段）

        Returns:
            dict with:
              lm_logits:         [B, vocab_size]
              multi_slot_logits: [B, 4, vocab_size]
        """
        B, S, T = input_ids.shape  # T = T_EVENT = 64

        # ── Intra-event: 每个 event 的 T 个 BPE token 先 embed 再 mean pool ──
        # input_ids [B, S, T] → flat [B*S, T] → embed [B*S, T, d_model]
        flat_ids = input_ids.reshape(B * S, T)                          # [B*S, T]
        token_emb = self.token_embedding(flat_ids)                      # [B*S, T, d_model]

        # padding mask：pad_id=0 的位置不计入均值
        pad_mask = (flat_ids != 0).float().unsqueeze(-1)                # [B*S, T, 1]
        sum_emb = (token_emb * pad_mask).sum(dim=1)                     # [B*S, d_model]
        denom = pad_mask.sum(dim=1).clamp(min=1.0)                      # [B*S, 1]
        event_repr = (sum_emb / denom).reshape(B, S, self.d_model)      # [B, S, d_model]

        # ── 序列位置编码 ──────────────────────────────────────────────────────
        # pos_encoding: [max_seq, d_model]，取前 S 位
        event_repr = event_repr + self.pos_encoding[:S].unsqueeze(0)    # [B, S, d_model]

        # ── Padding mask for TransformerEncoder：全 pad 的 event 位（input_ids 行全0）
        # key_padding_mask: True = ignore，形状 [B, S]
        event_pad_mask = (input_ids.sum(dim=-1) == 0)                   # [B, S]，全零行=pad event

        # ── TransformerEncoder [B, S, d_model] ──────────────────────────────
        hidden = self.transformer(
            event_repr,
            src_key_padding_mask=event_pad_mask,
        )  # [B, S, d_model]

        # ── 取最后一个非 pad event（近似末位，简洁 baseline）─────────────────
        # 方案：取非 pad event 中最后一个的位置；若全 pad 则取最后一位（安全回退）
        # 实现：有效位 mask [B, S]，逐样本找最大有效 index
        valid_mask = ~event_pad_mask                                     # [B, S]  True=有效
        # seq_lengths [B]: 最后一个有效位 index + 1（无有效位则 S-1 回退）
        # arange [S] 乘 valid_mask → 取 argmax 即最后一个有效位
        positions = torch.arange(S, device=input_ids.device).unsqueeze(0)  # [1, S]
        last_valid = (positions * valid_mask.long()).argmax(dim=1)          # [B]
        # 安全：若整行 valid_mask=False，argmax=0；这里用 clamp 保证不越界
        last_valid = last_valid.clamp(0, S - 1)

        # 从 hidden 按 last_valid 取对应位 [B, d_model]
        ctx = hidden[torch.arange(B, device=input_ids.device), last_valid]  # [B, d_model]

        # ── 输出头 ───────────────────────────────────────────────────────────
        lm_logits = self.lm_head(ctx)                                    # [B, vocab_size]
        ms_flat = self.multi_slot_head(ctx)                              # [B, 4*vocab_size]
        multi_slot_logits = ms_flat.reshape(B, 4, self.vocab_size)      # [B, 4, vocab_size]

        return {
            "lm_logits": lm_logits,
            "multi_slot_logits": multi_slot_logits,
        }

    def param_count(self) -> int:
        return sum(p.numel() for p in self.parameters())


# ─────────────────────────────────────────────────────────────────────────────
# 同口径指标计算
# ─────────────────────────────────────────────────────────────────────────────

def compute_metrics(
    model: BaselineTransformer,
    loader: DataLoader,
    device: str,
) -> Dict[str, float]:
    """同口径评测：language_modeling CE loss + multi_slot_acc (exact-match) + slot0_acc。

    对应 TCM 训练日志中的：
      language_modeling  (TCM 实测 6.5–6.9，卡平台)
      multi_slot_acc     (TCM 实测 ≈ 0)
      multi_slot_slot0_acc
    """
    model.eval()
    lm_loss_sum = 0.0
    ms_correct = 0
    ms_slot0_correct = 0
    ms_total = 0
    lm_total = 0

    lm_criterion = nn.CrossEntropyLoss(ignore_index=0)   # pad label=0 skip
    ms_criterion = nn.CrossEntropyLoss(ignore_index=0)   # pad label_token=0 skip

    with torch.no_grad():
        for batch in loader:
            batch = {k: v.to(device) for k, v in batch.items()}
            out = model(input_ids=batch["input_ids"])

            lm_logits = out["lm_logits"]           # [B, vocab_size]
            ms_logits = out["multi_slot_logits"]   # [B, 4, vocab_size]

            labels = batch["labels"]               # [B]  next-event BPE 首 token
            label_tokens = batch["label_tokens"]   # [B, 4]  next-event content 前4 token

            # language_modeling CE loss
            valid_lm = (labels != 0)
            if valid_lm.any():
                loss_lm = lm_criterion(lm_logits[valid_lm], labels[valid_lm])
                lm_loss_sum += loss_lm.item() * valid_lm.sum().item()
                lm_total += valid_lm.sum().item()

            # multi_slot exact-match acc（全 4 slot 都对才算 1·与 TCM evaluator 同口径）
            # ms_logits [B, 4, vocab_size] → pred [B, 4]
            preds = ms_logits.argmax(dim=-1)       # [B, 4]
            # 有效样本：label_tokens 至少 slot0 != 0
            valid_ms = (label_tokens[:, 0] != 0)   # [B]
            B_valid = valid_ms.sum().item()
            if B_valid > 0:
                lbl_v = label_tokens[valid_ms]      # [V, 4]
                pred_v = preds[valid_ms]            # [V, 4]
                # exact-match：4 个 slot 全对
                exact = (pred_v == lbl_v).all(dim=1)  # [V]
                ms_correct += exact.sum().item()
                # slot0 acc
                ms_slot0_correct += (pred_v[:, 0] == lbl_v[:, 0]).sum().item()
                ms_total += B_valid

    lm_ce = lm_loss_sum / max(lm_total, 1)
    ms_acc = ms_correct / max(ms_total, 1)
    ms_slot0 = ms_slot0_correct / max(ms_total, 1)

    model.train()
    return {
        "language_modeling_ce": lm_ce,
        "multi_slot_acc": ms_acc,
        "multi_slot_slot0_acc": ms_slot0,
        "eval_samples": ms_total,
    }


# ─────────────────────────────────────────────────────────────────────────────
# 训练循环
# ─────────────────────────────────────────────────────────────────────────────

def train_one_epoch(
    model: BaselineTransformer,
    optimizer: AdamW,
    loader: DataLoader,
    device: str,
    epoch: int,
    n_epochs: int,
) -> float:
    """单 epoch 训练。损失 = language_modeling CE + multi_slot CE (均值)。"""
    model.train()
    lm_crit = nn.CrossEntropyLoss(ignore_index=0)
    ms_crit = nn.CrossEntropyLoss(ignore_index=0)

    losses = []
    for batch in loader:
        batch = {k: v.to(device) for k, v in batch.items()}
        out = model(input_ids=batch["input_ids"])

        lm_logits = out["lm_logits"]           # [B, vocab_size]
        ms_logits = out["multi_slot_logits"]   # [B, 4, vocab_size]
        labels = batch["labels"]               # [B]
        label_tokens = batch["label_tokens"]   # [B, 4]

        # language_modeling loss
        loss_lm = lm_crit(lm_logits, labels)

        # multi_slot loss：逐 slot CE 均值
        # ms_logits [B, 4, vocab_size] → permute [B, vocab_size, 4] 供 CE(ignore=0)
        # 或分 slot 算：loop 4 slot
        ms_loss_slots = []
        for slot in range(4):
            sl = ms_crit(ms_logits[:, slot, :], label_tokens[:, slot])
            ms_loss_slots.append(sl)
        loss_ms = sum(ms_loss_slots) / len(ms_loss_slots)

        # 总 loss = 等权合并（与 TCM loss_weights 中 lm + multi_slot 同等对齐）
        loss = loss_lm + loss_ms

        optimizer.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        optimizer.step()

        losses.append(loss.item())

    avg = sum(losses) / max(len(losses), 1)
    print(f"  [train] epoch={epoch}/{n_epochs}  steps={len(losses)}  avg_loss={avg:.4f}")
    return avg


# ─────────────────────────────────────────────────────────────────────────────
# main
# ─────────────────────────────────────────────────────────────────────────────

def main():
    parser = argparse.ArgumentParser(
        description="baseline_transformer — 同口径对照 TCM 183M 的朴素 Transformer"
    )
    parser.add_argument(
        "--data-jsonl",
        type=str,
        default="/tmp/tcm_claude_sessions.jsonl",
        help="真实数据 jsonl 路径（与 TCM 实验完全相同文件）",
    )
    parser.add_argument("--epochs", type=int, default=8, help="训练轮数（默认 8·同 TCM）")
    parser.add_argument("--lr", type=float, default=1e-3, help="学习率（默认 1e-3·同 TCM）")
    parser.add_argument("--batch", type=int, default=8, help="batch size（默认 8·同 TCM）")
    parser.add_argument(
        "--d-model", type=int, default=960,
        help="Transformer hidden dim（默认 960·与 dim_ff=3840 组合 ≈180M·最接近 TCM 183M）",
    )
    parser.add_argument(
        "--nhead", type=int, default=16,
        help="attention heads（默认 16·960/16=60·整除）",
    )
    parser.add_argument(
        "--num-layers", type=int, default=12,
        help="Transformer encoder 层数（默认 12·同 TCM full）",
    )
    parser.add_argument(
        "--dim-ff", type=int, default=3840,
        help="FFN 中间维度（默认 3840·与 d_model=960 组合 ≈180M）",
    )
    parser.add_argument("--max-seq", type=int, default=64, help="event 序列最大长度（默认 64·同 TCM full）")
    parser.add_argument("--smoke", action="store_true", help="smoke 模式：3 epoch·快速验证流程")
    args = parser.parse_args()

    if args.smoke:
        args.epochs = 3

    print("=" * 72)
    print("baseline_transformer — 朴素 Transformer 同口径对照 TCM 183M")
    print("=" * 72)

    # ── 设备 ──────────────────────────────────────────────────────────────────
    device = "cuda" if torch.cuda.is_available() else "cpu"
    if device == "cuda":
        print(f"[device] CUDA: {torch.cuda.get_device_name(0)}")
    else:
        print(f"[device] CPU（警告：参数量 ≈180M·CPU 训练极慢·建议宇 GPU）")

    # ── 模型 ──────────────────────────────────────────────────────────────────
    model = BaselineTransformer(
        vocab_size=8192,       # 同 TCM BPE vocab
        d_model=args.d_model,
        nhead=args.nhead,
        num_layers=args.num_layers,
        dim_ff=args.dim_ff,
        dropout=0.1,
        max_seq=args.max_seq,
        t_event=T_EVENT,       # = 64，严格同口径
    ).to(device)

    n_params = model.param_count()
    print(f"\n[model] BaselineTransformer")
    print(f"  d_model={args.d_model}  nhead={args.nhead}  layers={args.num_layers}  dim_ff={args.dim_ff}")
    print(f"  vocab_size=8192  max_seq={args.max_seq}  t_event={T_EVENT}")
    print(f"  param_count = {n_params:,} ({n_params/1e6:.1f}M)  (默认 d_model=960/dim_ff=3840 ≈180M)")
    print(f"  对照目标: TCM full183M (hidden2048/layers12·183M)")
    print(f"  同口径: 同 BPE tokenizer / 同 input_ids[B,S,64] / 同 label / 同 label_tokens[B,4]")

    # ── 数据（严格复用 TCM 管道）────────────────────────────────────────────
    print(f"\n[data] 从 jsonl 加载（同 TCM 实验文件）: {args.data_jsonl}")
    episodes = load_episodes_from_jsonl(args.data_jsonl)
    print(f"[data] 加载 episode 数: {len(episodes)}")
    if not episodes:
        print("[data] 错误: 无数据·请确认 --data-jsonl 路径正确")
        sys.exit(1)

    n_total = len(episodes)
    n_train = max(1, int(n_total * 0.8))
    train_eps = episodes[:n_train]
    eval_eps = episodes[n_train:] or episodes[:max(1, n_total // 5)]
    print(f"[data] total={n_total}  train={len(train_eps)}  eval={len(eval_eps)}")

    # EpisodeSequenceDataset 直接 import 复用（同 TCM train_t3d.py）
    train_ds = EpisodeSequenceDataset(
        train_eps,
        max_seq=args.max_seq,
        vocab_size=8192,   # BPE 词表，同 full_tcm_config().vocab_size
    )
    eval_ds = EpisodeSequenceDataset(
        eval_eps,
        max_seq=args.max_seq,
        vocab_size=8192,
    )
    print(f"[data] train_ds={len(train_ds)}  eval_ds={len(eval_ds)}")
    if len(train_ds) == 0:
        print("[data] 错误: 有效训练样本=0（每个 episode 需 ≥2 events）")
        sys.exit(1)

    train_dl = DataLoader(
        train_ds, batch_size=args.batch, shuffle=True,
        collate_fn=collate_episode_batch, drop_last=False,
    )
    eval_dl = DataLoader(
        eval_ds, batch_size=args.batch, shuffle=False,
        collate_fn=collate_episode_batch, drop_last=False,
    )

    # ── 训练前 eval（baseline·epoch 0）──────────────────────────────────────
    print("\n[eval] 训练前基线（随机初始化）...")
    m0 = compute_metrics(model, eval_dl, device)
    print(f"  language_modeling_ce  = {m0['language_modeling_ce']:.4f}  "
          f"(TCM full183M 起点: ~6.5–6.9)")
    print(f"  multi_slot_acc        = {m0['multi_slot_acc']:.4f}  "
          f"(TCM full183M: ≈0·全程不升)")
    print(f"  multi_slot_slot0_acc  = {m0['multi_slot_slot0_acc']:.4f}")
    print(f"  eval_samples          = {m0['eval_samples']}")

    # ── 训练 ──────────────────────────────────────────────────────────────────
    optimizer = AdamW(model.parameters(), lr=args.lr)
    print(f"\n[train] {args.epochs} epoch  lr={args.lr}  batch={args.batch}  device={device}")

    t_start = time.time()
    train_losses = []
    for ep in range(1, args.epochs + 1):
        avg_loss = train_one_epoch(model, optimizer, train_dl, device, ep, args.epochs)
        train_losses.append(avg_loss)

    elapsed = time.time() - t_start
    head_avg = sum(train_losses[:max(1, len(train_losses)//5)]) / max(1, len(train_losses)//5)
    tail_avg = sum(train_losses[-max(1, len(train_losses)//5):]) / max(1, len(train_losses)//5)
    drop = (head_avg - tail_avg) / (head_avg + 1e-8) * 100
    print(f"\n[train] 完成  elapsed={elapsed:.1f}s")
    print(f"  head_avg_loss={head_avg:.4f}  tail_avg_loss={tail_avg:.4f}  drop={drop:.1f}%")

    # ── 训练后 eval ────────────────────────────────────────────────────────
    print("\n[eval] 训练后评测...")
    mf = compute_metrics(model, eval_dl, device)
    print(f"\n{'':=<72}")
    print(f"  对照结果（{args.epochs} epoch 后）：")
    print(f"{'':=<72}")
    print(f"  language_modeling_ce    = {mf['language_modeling_ce']:.4f}")
    print(f"  multi_slot_acc          = {mf['multi_slot_acc']:.4f}  (exact-match 4-slot)")
    print(f"  multi_slot_slot0_acc    = {mf['multi_slot_slot0_acc']:.4f}")
    print(f"  train loss drop         = {drop:.1f}%")
    print(f"  eval_samples            = {mf['eval_samples']}")
    print(f"{'':=<72}")
    print(f"\n  [对照] TCM full183M（同数据·1589ep·8epoch）：")
    print(f"    language_modeling     ≈ 6.5–6.9  (卡平台不降)")
    print(f"    multi_slot_acc        ≈ 0.000    (全程为 0)")
    print(f"    train loss            ≈ 12.x     (卡平台)")
    print(f"{'':=<72}")

    # ── 结论辅助判读 ─────────────────────────────────────────────────────────
    print("\n[结论辅助]")
    if mf["language_modeling_ce"] < 5.5 or mf["multi_slot_acc"] > 0.01:
        print("  => 朴素 Transformer 明显优于 TCM → 说明 (B) TCM 架构学习效率极低")
        print("     数据和任务本身 Transformer 可学·TCM 架构是瓶颈")
    elif mf["language_modeling_ce"] > 6.0 and mf["multi_slot_acc"] < 0.01:
        print("  => 两者相近·均卡住 → 可能 (A) 数据/任务本身太难（信号不足）")
        print("     需进一步确认数据多样性/episode 长度/任务定义")
    else:
        print("  => 中间态·需结合 train loss drop 进一步判断")
        print(f"     train_drop={drop:.1f}% "
              f"({'有下降信号' if drop > 5 else '几乎不降·信号弱'})")

    print(f"\n[param] BaselineTransformer param_count = {n_params:,} ({n_params/1e6:.1f}M)")
    print("[done]")


if __name__ == "__main__":
    main()
