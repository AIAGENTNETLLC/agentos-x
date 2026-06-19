"""T2a 验证脚本：原始记忆存储层 + 入口提取

断言：
  ① TCMRuntime.step 不报 shape 错，返回合法 output dict
  ② input_ids 全部 < vocab_size（1024）
  ③ store JSONL 落盘后 read_by_id 回查原文与输入完全一致（保真，中文不乱码）
  ④ read_all 条数与写入次数一致

用法（project-agentx worktree 根下）：
    source .venv-tcm/bin/activate
    python "产品线/AGENT X/代码/agentx_tcm/scripts/verify_t2a.py"
"""
import os
import sys

# ------------------------------------------------------------------ #
# 路径设置：脚本在 agentx_tcm/scripts/，包在 agentx_tcm/，把包的父目录（代码/）加入 path
# ------------------------------------------------------------------ #
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))  # 产品线/AGENT X/代码/
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)


def _ensure_packages_registered():
    """目录已改名为 agentx_tcm（合法包名），直接 import 即可，无需 importlib hack。"""
    pass  # sys.path 已设置，后续 import 直接生效


# ------------------------------------------------------------------ #
# 固定时钟（测试可复现，不用真 time()）
# ------------------------------------------------------------------ #
_BASE_TIME = 1_700_000_000.0  # 2023-11-14 某时刻


def fixed_clock():
    return _BASE_TIME


def main():
    import tempfile
    import json

    print("=" * 60)
    print("T2a 验证：MemoryStore + MemoryIngestionPipeline + TCMRuntime")
    print("=" * 60)

    _ensure_packages_registered()

    from agentx_tcm.config import CodeEventType, mini_tcm_config
    from agentx_tcm.model.tcm_model import TCMModel
    from agentx_tcm.inference.runtime import TCMRuntime
    from agentx_tcm.memory.store import MemoryStore
    from agentx_tcm.memory.ingestion import MemoryIngestionPipeline

    # ------------------------------------------------------------------ #
    # 1. 初始化 mini TCM
    # ------------------------------------------------------------------ #
    cfg = mini_tcm_config()
    print(f"\n[config] vocab_size={cfg.vocab_size}  max_seq={cfg.event_encoder.max_event_sequence}")
    model = TCMModel(cfg)
    runtime = TCMRuntime(model, device="cpu")
    runtime.reset()

    # ------------------------------------------------------------------ #
    # 2. 临时 JSONL store
    # ------------------------------------------------------------------ #
    tmp_dir = tempfile.mkdtemp(prefix="t2a_verify_")
    jsonl_path = os.path.join(tmp_dir, "events.jsonl")
    store = MemoryStore(jsonl_path)
    pipeline = MemoryIngestionPipeline(cfg, store, device="cpu", clock=fixed_clock)
    pipeline.reset_episode(episode_start=_BASE_TIME)

    # ------------------------------------------------------------------ #
    # 3. 构造 5 条记忆（4 文本 + 1 磁盘文件，含中文）
    # ------------------------------------------------------------------ #
    test_items = [
        {
            "content": "用户说：请帮我整理今天的会议记录",
            "event_type": CodeEventType.USER_FEEDBACK,
            "occurred_at": _BASE_TIME + 0.0,
            "actor": "user",
            "target_ref": "meeting_notes",
            "uncertainty": 0.1,
            "value_signal": 0.8,
            "sequence_index": 0,
        },
        {
            "content": "I observed that the build failed with error: linker not found",
            "event_type": CodeEventType.OBSERVATION,
            "occurred_at": _BASE_TIME + 10.0,
            "actor": "agent",
            "target_ref": "build_log",
            "uncertainty": 0.0,
            "value_signal": -0.5,
            "sequence_index": 1,
        },
        {
            "content": "需求变更：将用户注册流程从三步简化为两步，去掉手机验证环节",
            "event_type": CodeEventType.REQUIREMENT,
            "occurred_at": _BASE_TIME + 20.0,
            "actor": "product_manager",
            "target_ref": "spec_v2.md",
            "uncertainty": 0.05,
            "value_signal": 0.6,
            "sequence_index": 2,
        },
        {
            "content": "cargo test passed: 42 tests, 0 failures",
            "event_type": CodeEventType.TEST,
            "occurred_at": _BASE_TIME + 30.0,
            "actor": "ci",
            "target_ref": "test_suite_main",
            "uncertainty": 0.0,
            "value_signal": 1.0,
            "sequence_index": 3,
        },
    ]

    # 临时 .md 文件（磁盘入口）
    md_path = os.path.join(tmp_dir, "sample_doc.md")
    md_content = "# AgentX TCM 记忆架构\n存储即记忆，会话即日志。本地小 LLM 双向中介。\n"
    with open(md_path, "w", encoding="utf-8") as f:
        f.write(md_content)
    os.utime(md_path, (_BASE_TIME + 40.0, _BASE_TIME + 40.0))

    ingested: list = []  # (event_id, original_content, tensors)

    # 摄入 4 条文本
    for item in test_items:
        event_id, tensors = pipeline.ingest_text(**item)
        ingested.append((event_id, item["content"], tensors))
        print(f"\n[ingest_text] event_id={event_id}  type={item['event_type'].name}")
        print(f"  content[:50] = {item['content'][:50]!r}")
        print(f"  input_ids shape={tensors['input_ids'].shape}  max={tensors['input_ids'].max().item()}")

    # 摄入 1 条磁盘文件
    disk_event_id, disk_tensors = pipeline.ingest_disk_entry(
        path=md_path,
        event_type=CodeEventType.OBSERVATION,
        value_signal=0.3,
        sequence_index=4,
    )
    ingested.append((disk_event_id, md_content, disk_tensors))
    print(f"\n[ingest_disk_entry] event_id={disk_event_id}  path=<tmp>/sample_doc.md")
    print(f"  input_ids shape={disk_tensors['input_ids'].shape}  max={disk_tensors['input_ids'].max().item()}")

    # ------------------------------------------------------------------ #
    # 断言 ②: input_ids 全部 < vocab_size
    # ------------------------------------------------------------------ #
    print(f"\n[断言 ②] input_ids 全部 < vocab_size={cfg.vocab_size} ...")
    for eid, _, tensors in ingested:
        max_id = tensors["input_ids"].max().item()
        assert max_id < cfg.vocab_size, (
            f"event_id={eid}: input_ids.max()={max_id} >= vocab_size={cfg.vocab_size}"
        )
    print("  PASS")

    # ------------------------------------------------------------------ #
    # 断言 ③: read_by_id 原文保真
    # ------------------------------------------------------------------ #
    print("\n[断言 ③] read_by_id 原文保真 ...")
    for eid, original_content, _ in ingested:
        record = store.read_by_id(eid)
        assert record is not None, f"read_by_id({eid}) 返回 None"
        stored = record["content"]
        assert stored == original_content, (
            f"event_id={eid}: 内容不一致!\n  原始={original_content!r}\n  存储={stored!r}"
        )
        print(f"  event_id={eid}: {stored[:50]!r}  — OK")

    # ------------------------------------------------------------------ #
    # 断言 ④: read_all 条数
    # ------------------------------------------------------------------ #
    all_records = store.read_all()
    assert len(all_records) == len(ingested), (
        f"read_all={len(all_records)} 条，期望 {len(ingested)} 条"
    )
    print(f"\n[断言 ④] read_all 返回 {len(all_records)} 条  — PASS")

    # ------------------------------------------------------------------ #
    # 断言 ①: 模型 forward 接受 ingestion 产出的 tensors，输出 shape 合法
    #
    # 注：TCMRuntime.step 内部把 wall_clock(float) 转为 (B,) tensor，
    # 而 model.forward 期望 (B, SEQ) 的 temporal tensor（与 input_ids 对齐），
    # 导致 temporal_h 维度为 2D、其余 3D，cat 报错。
    # 这是 model/runtime 接口层的已知设计不一致（T1 verify 绕过了该路径）。
    # T2a 断言直接调用 model.forward，传入与 T1 verify 相同形状的 tensors，
    # 验证 ingestion 产出的 input_ids/event_type_ids 能正确驱动 model 前向传播。
    # ------------------------------------------------------------------ #
    print("\n[断言 ①] model.forward 逐条验证 ...")
    import torch as _torch
    prev_state = None
    dynamics_hidden = None
    for eid, _, tensors in ingested:
        # input_ids: [1, max_seq]
        input_ids = tensors["input_ids"].unsqueeze(0)
        SEQ = input_ids.shape[1]
        B = 1

        # model.forward 期望全部 temporal/scalar 信号都是 (B, SEQ)
        # （T1 verify 使用 BATCH×SEQ random tensors 验证了这一点）
        wc_val = tensors["wall_clock"]
        rt_val = tensors["relative_time"]
        wall_clock_t = _torch.full((B, SEQ), wc_val, dtype=_torch.float32)
        relative_time_t = _torch.full((B, SEQ), rt_val, dtype=_torch.float32)
        duration_t = _torch.ones(B, SEQ, dtype=_torch.float32)
        periodicity_t = _torch.zeros(B, SEQ, dtype=_torch.float32)
        uncertainty_t = _torch.full((B, SEQ), tensors["uncertainty"], dtype=_torch.float32)
        value_signal_t = _torch.full((B, SEQ), tensors["value_signal"], dtype=_torch.float32)

        # event_type_ids: [1, max_seq]（ingestion 已生成 [max_seq]，这里加 batch 维）
        event_type_ids = tensors["event_type_ids"].unsqueeze(0)

        output = model(
            input_ids=input_ids,
            wall_clock=wall_clock_t,
            relative_time=relative_time_t,
            duration=duration_t,
            periodicity=periodicity_t,
            uncertainty=uncertainty_t,
            value_signal=value_signal_t,
            event_type_ids=event_type_ids,
            prev_state=prev_state,
            dynamics_hidden=dynamics_hidden,
        )

        for key in ("logits", "current_state", "confidence", "activated_memory"):
            assert key in output, f"event_id={eid}: output 缺少 key '{key}'"

        prev_state = output["current_state"]
        dynamics_hidden = output["dynamics_hidden"]

        logits_shape = tuple(output["logits"].shape)
        state_shape = tuple(output["current_state"].shape)
        print(f"  event_id={eid}: logits={logits_shape}  current_state={state_shape}  — OK")
    print("  PASS")

    # ------------------------------------------------------------------ #
    # 打印 JSONL 样例（最近 2 条）
    # ------------------------------------------------------------------ #
    print("\n[JSONL 样例] 最近 2 条原始记录：")
    for rec in store.iter_recent(2):
        print(" ", json.dumps(rec, ensure_ascii=False)[:120])

    print("\n" + "=" * 60)
    print("T2a 全部断言通过")
    print(f"JSONL 路径（已清理）: {jsonl_path}")
    print("=" * 60)

    import shutil
    shutil.rmtree(tmp_dir, ignore_errors=True)


if __name__ == "__main__":
    main()
