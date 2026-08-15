"""forge_adapter.py — Forge V2 真实协作数据 → TCM TrainingEpisode JSONL

从 AgentNet Forge V2 HTTP API 拉取真实 agent 协作 tasks，
把每个 task 的 command 序列映射为 MemoryStore 兼容格式，
输出到 /tmp/tcm_forge_episodes.jsonl（可由 store_adapter.load_episodes_from_jsonl 直接加载）。

映射规则（P5 设计）：
  一个 task → 一个 episode
  task.name                         → seq=0  REQUIREMENT event (actor=forge_task)
  task.body（摘要文字）              → seq=1  OBSERVATION event (actor=task.recipient_actor 或 forge_task)
  task.content（大文本，需 GET 取）  → seq=2  OBSERVATION event (若存在)
  task.commit                        → DIFF event (若有 commit sha)
  task.status accepted/closed        → REVIEW event
  actor/recipient_actor              → event.actor

过滤：
  - 排除 legacy task（id 含 "legacy"）
  - 只取 seq >= 2 的真实多轮 task（信息更丰富）

用法：
  python scripts/forge_adapter.py [--output /tmp/tcm_forge_episodes.jsonl]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import time
from typing import Any, Dict, List, Optional

FORGE_BASE = os.environ.get("FORGE_API_BASE_URL", "http://127.0.0.1:18120")
DEFAULT_OUTPUT = "/tmp/tcm_forge_episodes.jsonl"
REQUEST_TIMEOUT = 15


# ---------------------------------------------------------------------------
# 工具函数
# ---------------------------------------------------------------------------

def _stable_id(prefix: str, *parts: Any, length: int = 16) -> str:
    payload = json.dumps(list(parts), sort_keys=True, separators=(",", ":")).encode("utf-8")
    return f"{prefix}_{hashlib.sha256(payload).hexdigest()[:length]}"


def _now() -> float:
    return time.time()


def _http_get(url: str, timeout: int = REQUEST_TIMEOUT) -> Optional[Dict]:
    """通过 subprocess curl 发起 GET（绕开 macOS Python 3.9 的 urllib socket 超时问题）。"""
    import subprocess
    try:
        result = subprocess.run(
            ["curl", "-s", "--max-time", str(timeout), url],
            capture_output=True, text=True, timeout=timeout + 5
        )
        if result.returncode != 0 or not result.stdout.strip():
            print(f"  [forge_adapter] GET {url} 失败: curl rc={result.returncode} stderr={result.stderr[:100]}")
            return None
        return json.loads(result.stdout)
    except (json.JSONDecodeError, Exception) as exc:
        print(f"  [forge_adapter] GET {url} 失败: {exc}")
        return None


# ---------------------------------------------------------------------------
# 拉取 Forge V2 任务列表（分页）
# ---------------------------------------------------------------------------

def fetch_all_real_tasks(min_seq: int = 2) -> List[Dict]:
    """拉取所有非 legacy、seq >= min_seq 的真实 task（分页翻完为止）。"""
    all_tasks: List[Dict] = []
    cursor: Optional[str] = None
    page = 0
    while True:
        url = f"{FORGE_BASE}/api/v2/tasks?limit=100"
        if cursor:
            url += f"&cursor={cursor}"
        data = _http_get(url)
        if not data:
            break
        items = data.get("items", [])
        for item in items:
            task = item.get("task", {})
            task_id: str = task.get("id", "")
            seq: int = task.get("seq", 0)
            if "legacy" in task_id:
                continue
            if seq < min_seq:
                continue
            all_tasks.append(task)
        cursor = data.get("next_cursor")
        page += 1
        if not cursor:
            break
        if page > 50:  # 安全上限
            break
    return all_tasks


# ---------------------------------------------------------------------------
# 取 task.content 大文本（按物理地址 GET）
# ---------------------------------------------------------------------------

def fetch_content_text(content_obj: Optional[Dict]) -> Optional[str]:
    """content_obj 是 task.content 字段：{id, kind, address: {content_id, ...}, ...}。
    尝试通过 content_id 拉全文（Forge 没有公开的 content GET 端点，这里退回 address 路径或 body）。
    """
    if not content_obj:
        return None
    # Forge V2 content store 的 HTTP 地址未公开 — 尝试推测路径
    content_id = content_obj.get("id") or (
        content_obj.get("address", {}).get("content_id") if isinstance(content_obj.get("address"), dict) else None
    )
    if content_id:
        url = f"{FORGE_BASE}/api/v2/content/{content_id}"
        data = _http_get(url, timeout=5)
        if data:
            return data.get("text") or data.get("body") or data.get("content")
    # 回退：返回 title 作为内容提示（总比空好）
    return content_obj.get("title")


# ---------------------------------------------------------------------------
# task → MemoryStore records（一条 task → 多条 record，同属一个 episode）
# ---------------------------------------------------------------------------

def task_to_records(task: Dict) -> List[Dict]:
    """将单个 Forge V2 task 映射为若干 MemoryStore 兼容的 record。

    record 格式（同 store_adapter.load_episodes_from_jsonl 期望）：
        {event_id, event_type, occurred_at, sequence_index, actor, target_ref, content, uncertainty, value_signal}

    event_type ∈ CodeEventType 枚举名称（REQUIREMENT / OBSERVATION / DIFF / REVIEW）。
    """
    task_id: str = task.get("id", "")
    task_name: str = task.get("name", "")
    task_body: str = task.get("body", "") or ""
    task_commit: str = task.get("commit", "") or ""
    task_status: str = task.get("status", "") or ""
    task_product: str = task.get("product", "") or ""
    task_layer: str = task.get("layer", "") or ""
    task_seq: int = task.get("seq", 0)
    recipient_actor: str = task.get("recipient_actor", "") or "forge_task"
    task_content_obj: Optional[Dict] = task.get("content")

    records: List[Dict] = []
    seq_idx = 0

    def _make_record(
        event_type: str,
        content: str,
        actor: str,
        target_ref: str = "",
        uncertainty: float = 0.0,
        value_signal: float = 0.0,
    ) -> Dict:
        nonlocal seq_idx
        rec = {
            "event_id": _stable_id("fev", task_id, seq_idx, content[:64]),
            "event_type": event_type,
            "occurred_at": _now(),
            "sequence_index": seq_idx,
            "actor": actor or "forge_task",
            "target_ref": target_ref or task_id,
            "content": content,
            "uncertainty": uncertainty,
            "value_signal": value_signal,
        }
        seq_idx += 1
        return rec

    # seq=0: REQUIREMENT — task 名称即任务规格
    if task_name:
        records.append(_make_record(
            event_type="REQUIREMENT",
            content=task_name,
            actor="forge_task",
            target_ref=task_id,
        ))

    # seq=1: OBSERVATION — task body（摘要）
    body_text = task_body.strip()
    if body_text:
        records.append(_make_record(
            event_type="OBSERVATION",
            content=body_text[:2000],  # 截断避免超长
            actor=recipient_actor,
            target_ref=task_id,
            value_signal=0.6 if task_seq >= 5 else 0.3,
        ))

    # seq=2（可选）: OBSERVATION — task.content 大文本（若可取到）
    if task_content_obj:
        content_text = fetch_content_text(task_content_obj)
        if content_text and content_text.strip():
            records.append(_make_record(
                event_type="OBSERVATION",
                content=content_text.strip()[:3000],
                actor=recipient_actor,
                target_ref=task_id,
                value_signal=0.7,
            ))

    # DIFF — commit sha（若有）
    if task_commit and len(task_commit) >= 7:
        commit_msg = f"commit:{task_commit} product:{task_product} layer:{task_layer} name:{task_name[:80]}"
        records.append(_make_record(
            event_type="DIFF",
            content=commit_msg,
            actor=recipient_actor,
            target_ref=task_commit,
            value_signal=0.8,
        ))

    # REVIEW — task 最终状态（accepted / closed / submitted）
    if task_status in ("accepted", "closed", "submitted"):
        verdict = f"status:{task_status} seq:{task_seq} task:{task_id} {task_name[:60]}"
        records.append(_make_record(
            event_type="REVIEW",
            content=verdict,
            actor=recipient_actor,
            target_ref=task_id,
            value_signal=1.0 if task_status == "accepted" else 0.8,
        ))

    return records


# ---------------------------------------------------------------------------
# 主入口
# ---------------------------------------------------------------------------

def run(output_path: str = DEFAULT_OUTPUT, min_seq: int = 2) -> Dict:
    print(f"[forge_adapter] 从 {FORGE_BASE} 拉取真实任务（min_seq={min_seq}）...")
    tasks = fetch_all_real_tasks(min_seq=min_seq)
    print(f"[forge_adapter] 拉到 {len(tasks)} 个真实多轮 task")

    all_records: List[Dict] = []
    episode_count = 0

    for task in tasks:
        records = task_to_records(task)
        if not records:
            continue
        # 为同一 episode 的 records 设置连续 sequence_index（已在 task_to_records 内顺序分配）
        all_records.extend(records)
        episode_count += 1

    # 写入 JSONL
    with open(output_path, "w", encoding="utf-8") as fh:
        for rec in all_records:
            fh.write(json.dumps(rec, ensure_ascii=False) + "\n")

    print(f"[forge_adapter] 写入 {len(all_records)} records，{episode_count} episodes → {output_path}")
    return {"episodes": episode_count, "records": len(all_records), "output": output_path}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Forge V2 真实协作数据 → TCM JSONL")
    parser.add_argument("--output", default=DEFAULT_OUTPUT, help="输出 JSONL 路径")
    parser.add_argument("--min-seq", type=int, default=2, help="最小 task seq（默认 2，过滤单轮任务）")
    args = parser.parse_args()
    result = run(output_path=args.output, min_seq=args.min_seq)
    print(json.dumps(result, ensure_ascii=False, indent=2))
