"""T2c 闭环验证：working_trace 写入 + 出口召回 + 原文回查

验证管线：喂事件 → write_working_trace → slot↔event_id 映射 → query 召回 → read_by_id 回查原文

注意：未训练随机参数下 attention 权重可能均匀/噪声，召回"相关性"不强是预期（T3 训练后才准）。
本脚本验证管线闭环通（写入→映射→召回→回查原文），非语义准确性。
"""

import sys
import os
import tempfile
import shutil

# 使包导入可用：脚本在 agentx_tcm/scripts/，包在 agentx_tcm/，需要把包的父目录（代码/）加入 path
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_CODE_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))  # 产品线/AGENT X/代码/
if _CODE_PARENT not in sys.path:
    sys.path.insert(0, _CODE_PARENT)

import torch
from agentx_tcm.config import mini_tcm_config, CodeEventType
from agentx_tcm.model.tcm_model import TCMModel
from agentx_tcm.inference.runtime import TCMRuntime
from agentx_tcm.memory.store import MemoryStore
from agentx_tcm.memory.ingestion import MemoryIngestionPipeline
from agentx_tcm.memory.retrieval import MemoryRetriever


def main():
    print("=" * 66)
    print("T2c 闭环验证：working_trace 写入 + 出口召回 + 原文回查")
    print("=" * 66)

    # ------------------------------------------------------------------ #
    # 初始化
    # ------------------------------------------------------------------ #
    cfg = mini_tcm_config()
    model = TCMModel(cfg)
    model.eval()
    runtime = TCMRuntime(model, device="cpu")
    runtime.reset()

    tmp_dir = tempfile.mkdtemp(prefix="tcm_t2c_verify_")
    store_path = os.path.join(tmp_dir, "memory.jsonl")
    store = MemoryStore(store_path)
    pipeline = MemoryIngestionPipeline(cfg, store, device="cpu")

    episode_start = 1_700_000_000.0
    pipeline.reset_episode(episode_start)

    # ------------------------------------------------------------------ #
    # 喂 5 条不同主题事件
    # ------------------------------------------------------------------ #
    events = [
        {"content": "用户说：我想要一个能自动整理文件的助手", "event_type": CodeEventType.OBSERVATION, "occurred_at": episode_start + 1.0, "value_signal": 0.9},
        {"content": "系统检测到磁盘使用率超过 90%，请立即清理", "event_type": CodeEventType.OBSERVATION, "occurred_at": episode_start + 2.0, "value_signal": 0.7},
        {"content": "用户反馈：上次的回答太长了，希望更简洁", "event_type": CodeEventType.OBSERVATION, "occurred_at": episode_start + 3.0, "value_signal": 0.85},
        {"content": "智能合约执行失败：余额不足，交易回滚", "event_type": CodeEventType.OBSERVATION, "occurred_at": episode_start + 4.0, "value_signal": 0.6},
        {"content": "用户问：如何用 Python 批量重命名文件夹下的所有文件？", "event_type": CodeEventType.OBSERVATION, "occurred_at": episode_start + 5.0, "value_signal": 0.95},
    ]

    print(f"\n【步骤 1】喂入 {len(events)} 条事件，写入 working_trace + 建立 slot↔event_id 映射")
    print("-" * 66)

    ingested_event_ids = []
    for i, ev in enumerate(events):
        event_id, tensors = pipeline.ingest_text(**ev)
        ingested_event_ids.append(event_id)

        input_ids = tensors["input_ids"].unsqueeze(0)
        event_type_ids = tensors["event_type_ids"].unsqueeze(0)

        step_out = runtime.step(
            input_ids=input_ids,
            wall_clock=tensors["wall_clock"],
            relative_time=tensors["relative_time"],
            duration=tensors["duration"],
            periodicity=tensors["periodicity"],
            uncertainty=tensors["uncertainty"],
            value_signal=tensors["value_signal"],
            event_type_ids=event_type_ids,
            event_id=event_id,
            write_trace=True,
        )
        slot_idx = runtime._slots_filled - 1  # 刚写入的槽位
        print(f"  事件 {i}: event_id={event_id}, slot={slot_idx}, content='{ev['content'][:30]}...'")

    print(f"\n  slots_filled={runtime._slots_filled}")
    print(f"  slot_to_event_id={runtime._slot_to_event_id}")

    # ------------------------------------------------------------------ #
    # 断言 1：slot↔event_id 映射正确（前 5 槽对应 event_id 0..4）
    # ------------------------------------------------------------------ #
    print("\n【断言 1】slot↔event_id 映射正确")
    for slot in range(len(events)):
        eid = runtime.get_slot_event_id(slot)
        expected = ingested_event_ids[slot]
        assert eid == expected, f"slot {slot} 映射错误: got {eid}, expected {expected}"
        print(f"  slot {slot} → event_id {eid}  ✓")

    # ------------------------------------------------------------------ #
    # 断言 2：store.read_by_id 回查原文保真
    # ------------------------------------------------------------------ #
    print("\n【断言 2】store.read_by_id 原文回查保真")
    for i, (ev, eid) in enumerate(zip(events, ingested_event_ids)):
        record = store.read_by_id(eid)
        assert record is not None, f"event_id={eid} 未落盘"
        assert record["content"] == ev["content"], (
            f"event_id={eid} 原文不一致\n  期望: {ev['content']}\n  实际: {record['content']}"
        )
        print(f"  event_id={eid}: 原文保真 ✓  '{record['content'][:35]}...'")

    # ------------------------------------------------------------------ #
    # 出口召回：query 与事件 4（文件相关）主题接近
    # ------------------------------------------------------------------ #
    retriever = MemoryRetriever(runtime, store)
    query_text = "如何用脚本批量处理文件？"

    print(f"\n【步骤 2】出口召回，query='{query_text}'")
    print("-" * 66)

    result = retriever.retrieve(query_text, pipeline, top_k=4)
    top_k = result["top_k"]

    print(f"  召回 top_k={len(top_k)} 条（未训练随机参数·权重均匀/噪声是预期）：")
    for item in top_k:
        content_preview = (item["content"] or "")[:45] if item["content"] else "（无原文）"
        print(f"    slot={item['slot']:2d}  weight={item['weight']:.4f}  "
              f"event_id={item['event_id']}  content='{content_preview}...'")

    # ------------------------------------------------------------------ #
    # 断言 3：working_trace 高权重 slot 能映射回 event_id
    # ------------------------------------------------------------------ #
    print("\n【断言 3】top_k slot 均能映射回 event_id")
    for item in top_k:
        assert item["event_id"] is not None, f"slot {item['slot']} 无 event_id 映射"
        print(f"  slot={item['slot']} → event_id={item['event_id']}  ✓")

    # ------------------------------------------------------------------ #
    # 断言 4：read_by_id 原文回查 content 与原始输入一致
    # ------------------------------------------------------------------ #
    print("\n【断言 4】top_k 原文与原始输入保真一致")
    for item in top_k:
        eid = item["event_id"]
        retrieved_content = item["content"]
        assert retrieved_content is not None, f"event_id={eid} content 为 None"
        # 从 ingested_event_ids 反查原始 content
        if eid < len(events):
            expected_content = events[eid]["content"]
            assert retrieved_content == expected_content, (
                f"event_id={eid} 原文不一致\n  期望: {expected_content}\n  实际: {retrieved_content}"
            )
        print(f"  event_id={eid}: 原文保真 ✓  '{retrieved_content[:40]}...'")

    # ------------------------------------------------------------------ #
    # 断言 5：summarize 返回非空·含原文片段
    # ------------------------------------------------------------------ #
    print("\n【步骤 3】summarize 输出")
    print("-" * 66)
    summary = retriever.summarize(query_text, pipeline, max_items=4)
    assert summary, "summarize 返回空字符串"
    assert "（" not in summary[:5] or "无" not in summary[:10], "summarize 返回错误占位消息"
    print(summary)

    # ------------------------------------------------------------------ #
    # 附加：value_memory top entries（可观测面）
    # ------------------------------------------------------------------ #
    print("\n【附加】value_memory 高范数槽（未训练·均匀随机·仅验证可调用）")
    print("-" * 66)
    vm_top = retriever.value_memory_top_entries(top_k=4)
    for entry in vm_top:
        print(f"  slot={entry['slot']:3d}  norm={entry['norm']:.4f}  "
              f"snippet={[f'{v:.3f}' for v in entry['vector_snippet_dim0_3']]}")

    # ------------------------------------------------------------------ #
    # 清理
    # ------------------------------------------------------------------ #
    shutil.rmtree(tmp_dir, ignore_errors=True)

    print("\n" + "=" * 66)
    print("T2c 全部断言通过 — 记忆闭环管线通")
    print("  喂事件 → write_working_trace → slot↔event_id 映射")
    print("  → query 召回 → read_by_id → 原文保真")
    print("  注：未训练随机参数下相关性弱是预期，T3 训练后语义才准")
    print("=" * 66)


if __name__ == "__main__":
    main()
