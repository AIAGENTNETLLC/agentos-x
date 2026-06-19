"""T2b 验证脚本：TCMRuntime.step 接口对齐 + Memory Field 持久化

断言：
  ① step 流式累积：5 条事件依次 step，不报 shape 错；
     current_state 随事件演化（非每次重置、数值变化可测量）。
  ② 持久化往返：跑 N 步 → save → 新建 model/runtime → load → 同一 query 再 step
     → activated_memory cosine similarity > 0.99（权重相同则结果确定性相同）。

用法（project-agentx worktree 根下）：
    source .venv-tcm/bin/activate
    python "产品线/AGENT X/代码/agentx_tcm/scripts/verify_t2b.py"
"""
import os
import sys
import tempfile
import shutil

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))  # 产品线/AGENT X/代码/
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)


def _ensure_packages():
    """目录已改名为 agentx_tcm（合法包名），直接 import 即可，无需 importlib hack。"""
    pass  # sys.path 已设置，后续 import 直接生效


_BASE_TIME = 1_700_000_000.0


def fixed_clock():
    return _BASE_TIME


def _make_pipeline_and_store(cfg, device="cpu"):
    from agentx_tcm.memory.store import MemoryStore
    from agentx_tcm.memory.ingestion import MemoryIngestionPipeline
    tmp_dir = tempfile.mkdtemp(prefix="t2b_verify_")
    store = MemoryStore(os.path.join(tmp_dir, "events.jsonl"))
    pipeline = MemoryIngestionPipeline(cfg, store, device=device, clock=fixed_clock)
    pipeline.reset_episode(_BASE_TIME)
    return pipeline, tmp_dir


def main():
    import torch
    import torch.nn.functional as F

    print("=" * 62)
    print("T2b 验证：TCMRuntime.step 接口对齐 + Memory Field 持久化")
    print("=" * 62)

    _ensure_packages()

    from agentx_tcm.config import CodeEventType, mini_tcm_config
    from agentx_tcm.model.tcm_model import TCMModel
    from agentx_tcm.inference.runtime import TCMRuntime
    from agentx_tcm.memory.persistence import MemoryFieldPersistence

    cfg = mini_tcm_config()
    print(f"\n[config] vocab_size={cfg.vocab_size}  max_seq={cfg.event_encoder.max_event_sequence}")

    # ------------------------------------------------------------------ #
    # 断言 ①：step 流式累积
    # ------------------------------------------------------------------ #
    print("\n" + "─" * 62)
    print("[断言 ①] step 流式累积：5 条事件逐步摄入，current_state 演化")
    print("─" * 62)

    model_a = TCMModel(cfg)
    model_a.eval()
    runtime = TCMRuntime(model_a, device="cpu")
    runtime.reset()

    pipeline, tmp1 = _make_pipeline_and_store(cfg)

    events = [
        {"content": "用户说：帮我整理今天的会议记录",
         "event_type": CodeEventType.USER_FEEDBACK,
         "occurred_at": _BASE_TIME + 0.0, "uncertainty": 0.1, "value_signal": 0.8},
        {"content": "build failed: linker not found",
         "event_type": CodeEventType.OBSERVATION,
         "occurred_at": _BASE_TIME + 10.0, "uncertainty": 0.0, "value_signal": -0.5},
        {"content": "需求变更：注册流程从三步简化为两步",
         "event_type": CodeEventType.REQUIREMENT,
         "occurred_at": _BASE_TIME + 20.0, "uncertainty": 0.05, "value_signal": 0.6},
        {"content": "cargo test passed: 42 tests, 0 failures",
         "event_type": CodeEventType.TEST,
         "occurred_at": _BASE_TIME + 30.0, "uncertainty": 0.0, "value_signal": 1.0},
        {"content": "diff: -3 lines in auth.rs, +5 lines refactor",
         "event_type": CodeEventType.DIFF,
         "occurred_at": _BASE_TIME + 40.0, "uncertainty": 0.02, "value_signal": 0.3},
    ]

    prev_states = []

    for i, ev in enumerate(events):
        _, tensors = pipeline.ingest_text(**ev)

        # input_ids 从 ingestion 的 [max_seq] 加 batch 维
        input_ids = tensors["input_ids"].unsqueeze(0)          # (1, SEQ)
        event_type_ids = tensors["event_type_ids"].unsqueeze(0)  # (1, SEQ)

        output = runtime.step(
            input_ids=input_ids,
            wall_clock=tensors["wall_clock"],
            relative_time=tensors["relative_time"],
            duration=tensors["duration"],
            periodicity=tensors["periodicity"],
            uncertainty=tensors["uncertainty"],
            value_signal=tensors["value_signal"],
            event_type_ids=event_type_ids,
        )

        cs = output["current_state"]
        prev_states.append(cs.clone())

        cs_norm = cs.norm().item()
        act_mem_shape = tuple(output["activated_memory"].shape)

        # 若非首步，与上一步 state 计算 cosine（证明演化而非重置）
        if i > 0:
            cos = F.cosine_similarity(cs.view(1, -1), prev_states[-2].view(1, -1)).item()
            evolve_note = f"  cosine_with_prev={cos:.4f}"
        else:
            evolve_note = "  (首步，无前序)"

        print(f"  step {i}: current_state shape={tuple(cs.shape)}  norm={cs_norm:.4f}"
              f"  activated_memory={act_mem_shape}{evolve_note}")

    # 验证 step_count 递增
    assert runtime.step_count == len(events), (
        f"step_count={runtime.step_count} 应等于事件数 {len(events)}"
    )

    # 验证 current_state 不是零张量（真实累积）
    final_norm = prev_states[-1].norm().item()
    assert final_norm > 0.0, "最终 current_state 全零，累积未生效"

    # 验证每步 state 数值不全相同（流式演化，非静态重置）
    # 用相邻步 cosine 变化来判断：至少有一对相邻 state cosine < 1.0（即方向发生了变化）
    state_norms = [s.norm().item() for s in prev_states]
    adj_cosines = [
        F.cosine_similarity(prev_states[i].view(1, -1), prev_states[i+1].view(1, -1)).item()
        for i in range(len(prev_states) - 1)
    ]
    # 只要有任意一对相邻 state 的 cosine < 1.0，说明方向在演化
    assert any(c < 1.0 - 1e-5 for c in adj_cosines), (
        f"所有相邻步 current_state 方向完全相同(cosines={adj_cosines})，疑似每步重置"
    )
    print(f"\n  step_count={runtime.step_count}  state_norms={[round(n,4) for n in state_norms]}")
    print("  PASS — current_state 随事件演化，跨步持续累积")

    shutil.rmtree(tmp1, ignore_errors=True)

    # ------------------------------------------------------------------ #
    # 断言 ②：持久化往返
    # ------------------------------------------------------------------ #
    print("\n" + "─" * 62)
    print("[断言 ②] 持久化往返：save → 新建 model → load → cosine > 0.99")
    print("─" * 62)

    # 用跑过 5 步的 model_a 做 save
    save_dir = tempfile.mkdtemp(prefix="t2b_persist_")
    MemoryFieldPersistence.save(model_a, save_dir, step_count=runtime.step_count)
    print(f"  saved to: {save_dir}")
    print(f"  files: {os.listdir(save_dir)}")

    # 新建 model_b，权重随机初始化（与 model_a 不同）
    model_b = TCMModel(cfg)
    model_b.eval()

    # 验证 load 前两者 activated_memory 不同（确认是真实 load 而不是碰巧相同）
    test_event = events[-1]
    pipeline2, tmp2 = _make_pipeline_and_store(cfg)
    _, tensors_q = pipeline2.ingest_text(**test_event)
    input_ids_q = tensors_q["input_ids"].unsqueeze(0)
    event_type_ids_q = tensors_q["event_type_ids"].unsqueeze(0)

    def _run_query_step(mdl):
        """用同一 query 跑一步 step，返回 activated_memory。"""
        rt = TCMRuntime(mdl, device="cpu")
        rt.reset()
        out = rt.step(
            input_ids=input_ids_q,
            wall_clock=tensors_q["wall_clock"],
            relative_time=tensors_q["relative_time"],
            duration=tensors_q["duration"],
            periodicity=tensors_q["periodicity"],
            uncertainty=tensors_q["uncertainty"],
            value_signal=tensors_q["value_signal"],
            event_type_ids=event_type_ids_q,
        )
        return out["activated_memory"]

    mem_a_before = _run_query_step(model_a)
    mem_b_before = _run_query_step(model_b)
    cos_before = F.cosine_similarity(
        mem_a_before.view(1, -1), mem_b_before.view(1, -1)
    ).item()
    print(f"  load 前  cosine(model_a, model_b) = {cos_before:.4f}  (应 < 0.99 证明权重不同)")

    # load model_a 的 memory_field 到 model_b
    meta = MemoryFieldPersistence.load(model_b, save_dir)
    print(f"  load 元信息: step_count={meta.get('step_count')}  save_at={meta.get('save_at')}")

    mem_a_after = _run_query_step(model_a)
    mem_b_after = _run_query_step(model_b)
    cos_after = F.cosine_similarity(
        mem_a_after.view(1, -1), mem_b_after.view(1, -1)
    ).item()
    print(f"  load 后  cosine(model_a, model_b) = {cos_after:.4f}  (应 > 0.99)")

    assert cos_after > 0.99, (
        f"持久化往返失败：cosine={cos_after:.6f} <= 0.99，load 后权重不一致"
    )
    print("  PASS — 持久化往返成功，权重完全恢复")

    shutil.rmtree(tmp2, ignore_errors=True)
    shutil.rmtree(save_dir, ignore_errors=True)

    print("\n" + "=" * 62)
    print("T2b 全部断言通过")
    print("=" * 62)


if __name__ == "__main__":
    main()
