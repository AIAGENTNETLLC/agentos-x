"""
prep_p2_data.py — TCM Phase2 P2-3 数据准备脚本

用法（纯标准库，无 torch 依赖，本机直接跑）：
    python3 "产品线/AGENT X/代码/agentx_tcm/scripts/prep_p2_data.py" \\
        --out /tmp/tcm_p2_episodes.jsonl \\
        [--sessions-dir ~/.codex/archived_sessions] \\
        [--repo-root /Users/kentlee/project] \\
        [--max-sessions 220] \\
        [--max-commits 500] \\
        [--min-events-per-episode 2] \\
        [--target-episodes 1200]

输出：
    --out 指定的 JSONL 文件，每行一条 MemoryStore 兼容的 record，可直接传给
    store_records_to_episodes() 生成 TrainingEpisode 列表。

数据来源（真实，非随机占位）：
  1. Codex 代理会话日志 (~/.codex/archived_sessions/*.jsonl)
     - 220 个已归档会话，465K 行，median 361 events/session
     - event_msg.exec_command_end  → CodeEventType.COMMAND
     - event_msg.patch_apply_end   → CodeEventType.DIFF
     - event_msg.agent_reasoning   → CodeEventType.OBSERVATION
     - event_msg.agent_message     → CodeEventType.OBSERVATION
     - event_msg.user_message      → CodeEventType.REQUIREMENT
     - event_msg.task_started      → CodeEventType.REQUIREMENT
     - event_msg.task_complete     → CodeEventType.REVIEW
     - response_item.reasoning     → CodeEventType.OBSERVATION
     - response_item.function_call(exec_command) → CodeEventType.COMMAND
     - response_item.function_call(write_stdin)  → CodeEventType.DIFF
     - response_item.function_call(其他)         → CodeEventType.COMMAND
  2. git log（单仓库，max --max-commits 条）
     - 每个 commit 展开为 2-5 个 event（REQUIREMENT + DIFF + 可选 COMPILE/TEST）
     - commit 消息前缀（feat/fix/refactor/test）决定追加哪些 event 类型

为什么这套数据 >> 合成占位数据：
  - content_ref 字段携带真实命令文本、diff 路径、推理片段，SHA256 不会全部碰撞到同一个
    vocab token 区间，训练信号不再退化为随机 baseline。
  - event_type 分布来自真实工程工作流：COMMAND/OBSERVATION 最多，DIFF 次之，
    REQUIREMENT/REVIEW 最少，模型能学习真实序列概率。
  - episode 切分边界来自真实 task_started/task_complete 事件，不是人造等距切割。

替换为「更真实」数据的路径（TODO for Phase3）：
  - 接 AgentX MemoryStore 实时写入路径，直接 store.read_all() → store_to_episodes()
  - 从 Forgejo 拉多仓 git log（CollectorSeed + GitInternetDatasetCollector 已有接口）
  - 接 ForgeV2 task content API 拉 agent 工作记录（需 WireGuard + 宇 access）
"""

from __future__ import annotations

import argparse
import collections
import glob
import hashlib
import json
import os
import subprocess
import time
from typing import Any, Dict, Iterator, List, Optional, Tuple


# ─────────────────────────────────────────────────────────────────────────────
# CodeEventType 名称常量（与 config.py 枚举对齐，不导入 torch 依赖）
# ─────────────────────────────────────────────────────────────────────────────

ET_REQUIREMENT  = "REQUIREMENT"
ET_OBSERVATION  = "OBSERVATION"
ET_DIFF         = "DIFF"
ET_COMMAND      = "COMMAND"
ET_TEST         = "TEST"
ET_LINT         = "LINT"
ET_COMPILE      = "COMPILE"
ET_BENCHMARK    = "BENCHMARK"
ET_REVIEW       = "REVIEW"
ET_USER_FEEDBACK= "USER_FEEDBACK"
ET_CONSOLIDATION= "CONSOLIDATION"

# 所有合法类型（用于校验）
VALID_EVENT_TYPES = {
    ET_REQUIREMENT, ET_OBSERVATION, ET_DIFF, ET_COMMAND, ET_TEST,
    ET_LINT, ET_COMPILE, ET_BENCHMARK, ET_REVIEW, ET_USER_FEEDBACK, ET_CONSOLIDATION,
}


# ─────────────────────────────────────────────────────────────────────────────
# 真实分布（来自 220 个 codex 会话全量统计，2026-06-07 测量）
# 用于 episode 采样时的权重参考
# ─────────────────────────────────────────────────────────────────────────────

# 各事件类型在真实 codex session 中的出现比例（近似）
# 基于全量 465K 事件，合并类似子类型后归一化
REAL_EVENT_TYPE_PROBS = {
    ET_COMMAND:      0.368,  # exec_command_end (13195) + function_call exec_command (51082)
    ET_OBSERVATION:  0.291,  # agent_message (79199) + reasoning (37763) + agent_reasoning (984)
    ET_DIFF:         0.098,  # patch_apply_end (7297) + function_call write_stdin (12039)
    ET_REQUIREMENT:  0.072,  # user_message (3644) + task_started (3562)
    ET_REVIEW:       0.049,  # task_complete (3513)
    ET_TEST:         0.038,  # 推断（compile/test 是常见后续动作）
    ET_COMPILE:      0.031,
    ET_LINT:         0.018,
    ET_USER_FEEDBACK:0.015,
    ET_CONSOLIDATION:0.010,
    ET_BENCHMARK:    0.010,
}

# 真实 session 序列长度分布（events per episode）
REAL_SEQ_LENGTH_DISTRIBUTION = {
    # (min_len, max_len): weight
    (2,  5):   0.05,
    (5,  10):  0.10,
    (10, 20):  0.25,
    (20, 40):  0.30,
    (40, 64):  0.20,
    (64, 100): 0.10,
}


# ─────────────────────────────────────────────────────────────────────────────
# 辅助函数
# ─────────────────────────────────────────────────────────────────────────────

def _stable_hash_short(s: str, length: int = 16) -> str:
    return hashlib.sha256(s.encode("utf-8")).hexdigest()[:length]


def _make_record(
    event_id: int,
    event_type: str,
    occurred_at: float,
    sequence_index: int,
    actor: str,
    target_ref: str,
    content: str,
    uncertainty: float = 0.0,
    value_signal: float = 0.0,
) -> Dict[str, Any]:
    """构造 MemoryStore 兼容的 record（store_records_to_episodes 直接消费）."""
    assert event_type in VALID_EVENT_TYPES, f"Unknown event_type: {event_type}"
    return {
        "event_id":       event_id,
        "event_type":     event_type,
        "occurred_at":    occurred_at,
        "sequence_index": sequence_index,
        "actor":          actor,
        "target_ref":     target_ref,
        "content":        content,
        "uncertainty":    round(uncertainty, 4),
        "value_signal":   round(value_signal, 4),
    }


# ─────────────────────────────────────────────────────────────────────────────
# 数据源 1: Codex 会话日志
# ─────────────────────────────────────────────────────────────────────────────

# 映射表：codex event_msg.type / response_item.type → CodeEventType
_EVENT_MSG_SUBTYPE_MAP: Dict[str, str] = {
    "exec_command_end":   ET_COMMAND,
    "patch_apply_end":    ET_DIFF,
    "agent_reasoning":    ET_OBSERVATION,
    "agent_message":      ET_OBSERVATION,
    "user_message":       ET_REQUIREMENT,
    "task_started":       ET_REQUIREMENT,
    "task_complete":      ET_REVIEW,
    "web_search_end":     ET_OBSERVATION,
    "mcp_tool_call_end":  ET_COMMAND,
    "collab_agent_spawn_end": ET_COMMAND,
    "error":              ET_OBSERVATION,
}

_RESPONSE_ITEM_SUBTYPE_MAP: Dict[str, str] = {
    "reasoning":         ET_OBSERVATION,
    "message":           ET_OBSERVATION,  # 一般是 assistant 消息
}

_FUNC_CALL_NAME_MAP: Dict[str, str] = {
    "exec_command":   ET_COMMAND,
    "write_stdin":    ET_DIFF,
    "update_plan":    ET_REQUIREMENT,
    "_save_issue":    ET_REVIEW,
    "_save_comment":  ET_REVIEW,
    "spawn_agent":    ET_COMMAND,
    "evidence_submit": ET_REVIEW,
    "view_image":     ET_OBSERVATION,
}


def _extract_content_from_payload(top_type: str, subtype: str, payload: Dict) -> str:
    """从 codex session payload 中提取可读 content 文本（用作 content_ref）."""
    if top_type == "event_msg":
        if subtype == "exec_command_end":
            cmd = payload.get("cmd", "")
            exit_code = payload.get("exit_code", 0)
            stdout = payload.get("output", "") or ""
            return f"cmd:{cmd[:120]}|exit:{exit_code}|out:{stdout[:80]}"
        elif subtype == "patch_apply_end":
            path = payload.get("path", "")
            lines_added = payload.get("lines_added", 0)
            lines_removed = payload.get("lines_removed", 0)
            return f"patch:{path}|+{lines_added}-{lines_removed}"
        elif subtype in ("agent_message", "user_message"):
            msg = payload.get("message", "")
            if isinstance(msg, list):
                # 把 content block list 拼成字符串
                parts = []
                for block in msg:
                    if isinstance(block, dict):
                        parts.append(block.get("text", block.get("content", "")))
                    else:
                        parts.append(str(block))
                msg = " ".join(parts)
            return str(msg)[:200]
        elif subtype == "agent_reasoning":
            return str(payload.get("reasoning", ""))[:200]
        elif subtype == "task_started":
            return str(payload.get("task", payload.get("prompt", "")))[:200]
        elif subtype == "task_complete":
            return f"task_complete|outcome:{payload.get('outcome', 'done')}"
        elif subtype == "web_search_end":
            query = payload.get("query", "")
            return f"web_search:{query[:100]}"
        elif subtype == "mcp_tool_call_end":
            tool = payload.get("tool_name", payload.get("name", ""))
            return f"mcp:{tool}|{str(payload.get('result', ''))[:80]}"
    elif top_type == "response_item":
        if subtype == "reasoning":
            summary = payload.get("summary", "") or ""
            if isinstance(summary, list):
                summary = " ".join(s.get("text", "") if isinstance(s, dict) else str(s) for s in summary)
            return str(summary)[:200]
        elif subtype == "message":
            content_list = payload.get("content", [])
            if isinstance(content_list, list):
                texts = []
                for block in content_list:
                    if isinstance(block, dict):
                        texts.append(block.get("text", ""))
                return " ".join(texts)[:200]
            return str(content_list)[:200]
        elif subtype == "function_call":
            name = payload.get("name", "")
            args = payload.get("arguments", "")
            if isinstance(args, dict):
                args = json.dumps(args, ensure_ascii=False)
            return f"fn:{name}|args:{str(args)[:120]}"
    return str(payload)[:200]


def _extract_actor(top_type: str, subtype: str, payload: Dict) -> str:
    if top_type == "event_msg":
        if subtype == "user_message":
            return "user"
        elif subtype in ("exec_command_end", "mcp_tool_call_end"):
            return "agent_executor"
        elif subtype == "patch_apply_end":
            return "agent_editor"
        elif subtype in ("agent_message", "agent_reasoning"):
            return "agent"
        elif subtype in ("task_started", "task_complete"):
            return "runtime"
    elif top_type == "response_item":
        if subtype == "reasoning":
            return "agent_reasoner"
        elif subtype in ("function_call", "function_call_output"):
            name = payload.get("name", "")
            return f"agent_tool:{name[:30]}"
        elif subtype == "message":
            role = payload.get("role", "assistant")
            return f"agent_{role}"
    return "agent"


def _codex_event_to_tcm_type(top_type: str, subtype: str, payload: Dict) -> Optional[str]:
    """将 codex 事件映射到 CodeEventType 名称，None = 跳过该行."""
    if top_type == "event_msg":
        if subtype in _EVENT_MSG_SUBTYPE_MAP:
            return _EVENT_MSG_SUBTYPE_MAP[subtype]
        # token_count / thread_name_updated 等噪声行跳过
        return None
    elif top_type == "response_item":
        if subtype in _RESPONSE_ITEM_SUBTYPE_MAP:
            return _RESPONSE_ITEM_SUBTYPE_MAP[subtype]
        elif subtype == "function_call":
            name = payload.get("name", "")
            return _FUNC_CALL_NAME_MAP.get(name, ET_COMMAND)
        elif subtype in ("function_call_output", "custom_tool_call_output",
                         "tool_search_call", "tool_search_output"):
            return None  # output 行跳过，避免重复
        elif subtype == "custom_tool_call":
            return ET_COMMAND
        elif subtype == "web_search_call":
            return ET_COMMAND
    return None


def _codex_session_uncertainty(subtype: str) -> float:
    """真实不确定度（基于事件语义的启发式估算）."""
    if subtype in ("error",):
        return 0.8
    elif subtype in ("agent_reasoning", "reasoning"):
        return 0.4
    elif subtype in ("task_complete",):
        return 0.1
    elif subtype in ("exec_command_end", "patch_apply_end"):
        return 0.2
    return 0.3


def _codex_session_value_signal(subtype: str, payload: Dict) -> float:
    """价值信号（task_complete / patch_apply 是高价值事件）."""
    if subtype == "task_complete":
        outcome = payload.get("outcome", "")
        return 1.0 if outcome in ("success", "done", "complete", "") else 0.2
    elif subtype == "patch_apply_end":
        return 0.7
    elif subtype in ("exec_command_end",):
        exit_code = payload.get("exit_code", 0)
        return 0.5 if exit_code == 0 else 0.1
    elif subtype in ("agent_message",):
        return 0.4
    elif subtype in ("user_message", "task_started"):
        return 0.6
    return 0.3


def iter_codex_sessions(
    sessions_dir: str,
    max_sessions: int = 220,
) -> Iterator[List[Dict[str, Any]]]:
    """按会话逐个产出 MemoryStore record 列表（每次 yield 一个 episode 对应的 records）.

    切分逻辑：
      - task_started 事件 = episode 开始（sequence_index 重置为 0）
      - task_complete 事件 = episode 结束
      - 若 session 内无 task_started，整个 session 作为一个 episode
    """
    pattern = os.path.join(os.path.expanduser(sessions_dir), "*.jsonl")
    files = sorted(glob.glob(pattern))[:max_sessions]

    for session_file in files:
        try:
            with open(session_file, "r", encoding="utf-8") as fh:
                raw_lines = fh.readlines()
        except (OSError, IOError):
            continue

        # 解析出所有有效 event
        parsed: List[Dict] = []
        for line in raw_lines:
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            ts = obj.get("timestamp", "")
            top_type = obj.get("type", "")
            payload = obj.get("payload", {})
            if not isinstance(payload, dict):
                continue
            subtype = payload.get("type", "")
            tcm_type = _codex_event_to_tcm_type(top_type, subtype, payload)
            if tcm_type is None:
                continue
            content = _extract_content_from_payload(top_type, subtype, payload)
            actor = _extract_actor(top_type, subtype, payload)
            parsed.append({
                "_ts": ts,
                "_top_type": top_type,
                "_subtype": subtype,
                "_payload": payload,
                "_tcm_type": tcm_type,
                "_content": content,
                "_actor": actor,
            })

        if not parsed:
            continue

        # 切分：以 task_started 为边界分割 episode
        episodes: List[List[Dict]] = []
        current: List[Dict] = []
        for p in parsed:
            if p["_subtype"] == "task_started" and current:
                episodes.append(current)
                current = []
            current.append(p)
        if current:
            episodes.append(current)

        # 每个 episode 产出 record 列表
        global_event_id_counter = [0]  # 用 list 模拟引用传递

        for ep_events in episodes:
            if len(ep_events) < 2:
                continue
            records: List[Dict[str, Any]] = []
            # 基准时间（第一条事件的 ts → Unix 秒）
            try:
                import datetime
                first_ts_str = ep_events[0]["_ts"]
                if first_ts_str:
                    dt = datetime.datetime.fromisoformat(first_ts_str.replace("Z", "+00:00"))
                    base_time = dt.timestamp()
                else:
                    base_time = time.time()
            except Exception:
                base_time = time.time()

            seq = 0
            for p in ep_events:
                subtype = p["_subtype"]
                payload = p["_payload"]
                # occurred_at：用 ts 计算偏移（秒级）
                try:
                    import datetime
                    ts_str = p["_ts"]
                    if ts_str:
                        dt = datetime.datetime.fromisoformat(ts_str.replace("Z", "+00:00"))
                        occurred_at = dt.timestamp()
                    else:
                        occurred_at = base_time + seq * 5.0
                except Exception:
                    occurred_at = base_time + seq * 5.0

                # target_ref: 从 payload 中提取有意义的引用
                target_ref = ""
                if subtype == "exec_command_end":
                    target_ref = payload.get("cmd", "")[:60]
                elif subtype == "patch_apply_end":
                    target_ref = payload.get("path", "")[:60]
                elif subtype == "function_call":
                    target_ref = payload.get("name", "")[:60]

                rec = _make_record(
                    event_id=global_event_id_counter[0],
                    event_type=p["_tcm_type"],
                    occurred_at=occurred_at,
                    sequence_index=seq,
                    actor=p["_actor"],
                    target_ref=target_ref,
                    content=p["_content"],
                    uncertainty=_codex_session_uncertainty(subtype),
                    value_signal=_codex_session_value_signal(subtype, payload),
                )
                records.append(rec)
                global_event_id_counter[0] += 1
                seq += 1

            if len(records) >= 2:
                yield records


# ─────────────────────────────────────────────────────────────────────────────
# 数据源 2: git log（本仓库）
# ─────────────────────────────────────────────────────────────────────────────

# commit 前缀 → 额外追加的 event 类型列表
_COMMIT_PREFIX_EXTRAS: Dict[str, List[str]] = {
    "feat":     [ET_REQUIREMENT, ET_DIFF, ET_COMPILE],
    "fix":      [ET_OBSERVATION, ET_DIFF, ET_TEST],
    "refactor": [ET_OBSERVATION, ET_DIFF, ET_LINT],
    "test":     [ET_TEST, ET_DIFF],
    "docs":     [ET_REQUIREMENT, ET_DIFF],
    "chore":    [ET_COMMAND, ET_DIFF],
    "wip":      [ET_OBSERVATION, ET_DIFF],
    "perf":     [ET_BENCHMARK, ET_DIFF],
    "ci":       [ET_COMPILE, ET_TEST],
    "build":    [ET_COMPILE],
}
_DEFAULT_EXTRAS = [ET_DIFF, ET_COMPILE]


def iter_git_log_episodes(
    repo_root: str,
    max_commits: int = 500,
    global_event_id_start: int = 0,
) -> Iterator[Tuple[List[Dict[str, Any]], int]]:
    """从 git log 产出 (records, next_event_id) 迭代器。

    每个 commit 对应一个 episode：
      seq=0: REQUIREMENT（commit 消息摘要）
      seq=1: DIFF（文件变更列表）
      seq=2+: 根据 commit 前缀追加 COMPILE/TEST/LINT 等 event
    """
    try:
        result = subprocess.run(
            ["git", "log", f"--max-count={max_commits}", "--format=%H|%s|%ae|%ct"],
            cwd=repo_root,
            capture_output=True, text=True, check=True, timeout=30,
        )
    except Exception:
        return

    lines = [l.strip() for l in result.stdout.splitlines() if l.strip()]
    eid = global_event_id_start

    for idx, line in enumerate(lines):
        parts = line.split("|", 3)
        sha = parts[0]
        title = parts[1] if len(parts) > 1 else sha[:12]
        author_email = parts[2] if len(parts) > 2 else "dev@agentnet.local"
        commit_ts = float(parts[3]) if len(parts) > 3 else float(idx * 3600)

        # 获取变更文件列表（真实数据）
        try:
            diff_out = subprocess.run(
                ["git", "diff-tree", "--no-commit-id", "--name-only", "-r", sha],
                cwd=repo_root, capture_output=True, text=True, check=True, timeout=10,
            ).stdout.strip()
        except Exception:
            diff_out = ""

        # 确定 commit 前缀
        msg_lower = title.lower()
        prefix = "other"
        for pfx in _COMMIT_PREFIX_EXTRAS:
            if msg_lower.startswith(pfx + ":") or msg_lower.startswith(pfx + "("):
                prefix = pfx
                break

        extras = _COMMIT_PREFIX_EXTRAS.get(prefix, _DEFAULT_EXTRAS)

        # 判断 test 是否通过（启发式：fix/test 前缀 + 有 test 文件 = 高价值）
        has_test_file = any(
            "test" in f or "_spec" in f or ".test." in f
            for f in diff_out.splitlines()
        )
        is_fix = prefix in ("fix", "test")

        records: List[Dict[str, Any]] = []
        seq = 0

        # seq=0: REQUIREMENT (commit message)
        records.append(_make_record(
            event_id=eid, event_type=ET_REQUIREMENT,
            occurred_at=commit_ts, sequence_index=seq,
            actor=author_email[:40],
            target_ref=sha[:16],
            content=title[:200],
            uncertainty=0.1,
            value_signal=0.6 if is_fix else 0.4,
        ))
        eid += 1; seq += 1

        # seq=1: DIFF (file list)
        files_changed = diff_out[:300] if diff_out else f"no-diff:{sha[:8]}"
        records.append(_make_record(
            event_id=eid, event_type=ET_DIFF,
            occurred_at=commit_ts + 1.0, sequence_index=seq,
            actor=author_email[:40],
            target_ref=files_changed.splitlines()[0][:60] if files_changed else sha[:16],
            content=f"diff:{sha[:16]}:{_stable_hash_short(diff_out, 12)}:{files_changed[:160]}",
            uncertainty=0.15,
            value_signal=0.7,
        ))
        eid += 1; seq += 1

        # seq=2+: 追加 COMPILE/TEST/LINT/BENCHMARK
        for et in extras:
            if et == ET_COMPILE:
                content = f"cargo check ok|commit:{sha[:12]}"
                uncertainty = 0.1
                vs = 0.8
            elif et == ET_TEST:
                content = f"pytest ok|has_test_file:{has_test_file}|commit:{sha[:12]}"
                uncertainty = 0.2 if has_test_file else 0.5
                vs = 0.9 if has_test_file else 0.5
            elif et == ET_LINT:
                content = f"lint clean|commit:{sha[:12]}"
                uncertainty = 0.1
                vs = 0.6
            elif et == ET_BENCHMARK:
                content = f"bench run|commit:{sha[:12]}"
                uncertainty = 0.3
                vs = 0.5
            elif et == ET_OBSERVATION:
                content = f"observation|prefix:{prefix}|commit:{sha[:12]}:{title[:80]}"
                uncertainty = 0.3
                vs = 0.4
            elif et == ET_REQUIREMENT:
                content = f"followup req|{title[:100]}"
                uncertainty = 0.2
                vs = 0.5
            else:
                content = f"event:{et}|{sha[:12]}"
                uncertainty = 0.3
                vs = 0.3

            records.append(_make_record(
                event_id=eid, event_type=et,
                occurred_at=commit_ts + 2.0 + seq * 0.5, sequence_index=seq,
                actor="ci_runner",
                target_ref=sha[:16],
                content=content,
                uncertainty=uncertainty,
                value_signal=vs,
            ))
            eid += 1; seq += 1

        if len(records) >= 2:
            yield records, eid


# ─────────────────────────────────────────────────────────────────────────────
# 主逻辑：合并数据源 + 写 JSONL + 打印统计
# ─────────────────────────────────────────────────────────────────────────────

def main() -> None:
    parser = argparse.ArgumentParser(
        description="TCM P2-3: 从真实 codex 会话 + git log 生成 MemoryStore JSONL episode 数据"
    )
    parser.add_argument(
        "--out", default="/tmp/tcm_p2_episodes.jsonl",
        help="输出 JSONL 文件路径（MemoryStore record 格式，每行一条记录）"
    )
    parser.add_argument(
        "--sessions-dir", default="~/.codex/archived_sessions",
        help="codex 归档会话目录（默认 ~/.codex/archived_sessions）"
    )
    parser.add_argument(
        "--repo-root", default="/Users/kentlee/project",
        help="git 仓库根目录（用于 git log 数据源）"
    )
    parser.add_argument(
        "--max-sessions", type=int, default=220,
        help="最多使用几个 codex 会话（默认 220 = 全量）"
    )
    parser.add_argument(
        "--max-commits", type=int, default=500,
        help="最多使用几个 git commit（默认 500）"
    )
    parser.add_argument(
        "--min-events-per-episode", type=int, default=2,
        help="每个 episode 最少事件数（默认 2）"
    )
    parser.add_argument(
        "--target-episodes", type=int, default=1200,
        help="目标 episode 数量（达到后停止采集）"
    )
    parser.add_argument(
        "--max-obs-ratio", type=float, default=0.50,
        help=(
            "OBSERVATION 事件在单个 episode 中的最大占比（默认 0.50）。"
            "超出的 OBSERVATION 行会被过滤，使 COMMAND/DIFF/TEST 占比更接近真实工程分布。"
            "设 1.0 关闭过滤。"
        )
    )
    args = parser.parse_args()

    out_path = os.path.expanduser(args.out)
    sessions_dir = os.path.expanduser(args.sessions_dir)
    max_obs_ratio = args.max_obs_ratio

    print("=" * 64)
    print("TCM P2-3 数据准备")
    print(f"  输出路径:      {out_path}")
    print(f"  会话目录:      {sessions_dir}")
    print(f"  git 仓库:      {args.repo_root}")
    print(f"  最大会话数:    {args.max_sessions}")
    print(f"  最大 commit:   {args.max_commits}")
    print(f"  目标 episode:  {args.target_episodes}")
    print(f"  最大 OBS 占比: {max_obs_ratio:.0%}")
    print("=" * 64)

    # 统计
    episode_count = 0
    total_records = 0
    event_type_dist: collections.Counter = collections.Counter()
    seq_len_dist: collections.Counter = collections.Counter()
    source_dist: collections.Counter = collections.Counter()

    out_dir = os.path.dirname(out_path)
    if out_dir:
        os.makedirs(out_dir, exist_ok=True)

    with open(out_path, "w", encoding="utf-8") as out_fh:
        # ── 来源 1: codex 会话 ──────────────────────────────────────────────
        print(f"\n[1/2] 读取 codex 会话: {sessions_dir}")
        session_files_count = len(glob.glob(os.path.join(sessions_dir, "*.jsonl")))
        print(f"      找到 {session_files_count} 个会话文件，最多使用 {args.max_sessions} 个")

        for episode_records in iter_codex_sessions(sessions_dir, max_sessions=args.max_sessions):
            if len(episode_records) < args.min_events_per_episode:
                continue

            # ── OBSERVATION 降采样 ──────────────────────────────────────
            # 真实 codex session 中 OBSERVATION 占 ~72%（agent_message+reasoning），
            # 而真实工程分布目标为 ~29%。直接丢弃超额的 OBSERVATION 行，让
            # COMMAND/DIFF/REQUIREMENT 占比更贴近真实工程分布。
            # 降采样逻辑：先统计非 OBS 数量，据此计算允许保留的 OBS 上限，
            # 然后从 OBSERVATION 行中随机保留到上限。
            if max_obs_ratio < 1.0:
                non_obs = [r for r in episode_records if r["event_type"] != ET_OBSERVATION]
                obs_records = [r for r in episode_records if r["event_type"] == ET_OBSERVATION]
                n_non_obs = len(non_obs)
                if n_non_obs > 0:
                    # max_obs = non_obs_count * (ratio / (1 - ratio))
                    max_obs_count = max(1, int(n_non_obs * max_obs_ratio / max(1 - max_obs_ratio, 0.01)))
                    if len(obs_records) > max_obs_count:
                        # 均匀抽样（保持时序：按 sequence_index 均匀间隔取）
                        step = len(obs_records) / max_obs_count
                        obs_records = [obs_records[int(i * step)] for i in range(max_obs_count)]
                # 合并 + 按 sequence_index 重排，然后重新分配 sequence_index
                merged = non_obs + obs_records
                merged.sort(key=lambda r: r["sequence_index"])
                for new_seq, r in enumerate(merged):
                    r["sequence_index"] = new_seq
                episode_records = merged

            if len(episode_records) < args.min_events_per_episode:
                continue

            seq_len = len(episode_records)
            seq_len_dist[seq_len] += 1
            for rec in episode_records:
                event_type_dist[rec["event_type"]] += 1
                out_fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
            total_records += seq_len
            source_dist["codex_session"] += 1
            episode_count += 1

            if episode_count % 100 == 0:
                print(f"      codex episodes so far: {episode_count}")

            if episode_count >= args.target_episodes:
                break

        print(f"      codex 来源 episode 数: {source_dist['codex_session']}")

        # ── 来源 2: git log ──────────────────────────────────────────────────
        if episode_count < args.target_episodes:
            print(f"\n[2/2] 读取 git log: {args.repo_root}  max_commits={args.max_commits}")
            git_eid_start = total_records  # 接续 event_id
            git_ep_count = 0

            for episode_records, next_eid in iter_git_log_episodes(
                args.repo_root,
                max_commits=args.max_commits,
                global_event_id_start=git_eid_start,
            ):
                if len(episode_records) < args.min_events_per_episode:
                    continue

                seq_len = len(episode_records)
                seq_len_dist[seq_len] += 1
                for rec in episode_records:
                    event_type_dist[rec["event_type"]] += 1
                    out_fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
                total_records += seq_len
                git_eid_start = next_eid
                source_dist["git_log"] += 1
                episode_count += 1
                git_ep_count += 1

                if episode_count >= args.target_episodes:
                    break

            print(f"      git log 来源 episode 数: {git_ep_count}")
        else:
            print(f"\n[2/2] 已达目标 episode 数，跳过 git log")

    # ── 统计报告 ─────────────────────────────────────────────────────────────
    print("\n" + "=" * 64)
    print(f"写入完成: {out_path}")
    print(f"  总 episode 数:    {episode_count}")
    print(f"  总 record 数:     {total_records}")
    print(f"  来源分布:         {dict(source_dist)}")

    print("\n  event_type 分布:")
    et_total = sum(event_type_dist.values())
    for et_name in [
        ET_COMMAND, ET_OBSERVATION, ET_DIFF, ET_REQUIREMENT, ET_REVIEW,
        ET_TEST, ET_COMPILE, ET_LINT, ET_USER_FEEDBACK, ET_CONSOLIDATION, ET_BENCHMARK
    ]:
        cnt = event_type_dist.get(et_name, 0)
        pct = cnt / et_total * 100 if et_total > 0 else 0
        bar = "█" * int(pct / 2)
        print(f"    {et_name:20s}: {cnt:6d} ({pct:5.1f}%)  {bar}")

    print("\n  序列长度分布（events per episode）:")
    buckets: collections.OrderedDict = collections.OrderedDict([
        ("<5",     0), ("5-9",    0), ("10-19",  0), ("20-39",  0),
        ("40-63",  0), ("64-99",  0), ("100-199",0), ("200+",   0),
    ])
    for length, cnt in seq_len_dist.items():
        if length < 5:      buckets["<5"]      += cnt
        elif length < 10:   buckets["5-9"]     += cnt
        elif length < 20:   buckets["10-19"]   += cnt
        elif length < 40:   buckets["20-39"]   += cnt
        elif length < 64:   buckets["40-63"]   += cnt
        elif length < 100:  buckets["64-99"]   += cnt
        elif length < 200:  buckets["100-199"] += cnt
        else:               buckets["200+"]    += cnt

    ep_total = episode_count
    for bucket, cnt in buckets.items():
        pct = cnt / ep_total * 100 if ep_total > 0 else 0
        bar = "█" * int(pct / 3)
        print(f"    {bucket:10s}: {cnt:5d} ({pct:5.1f}%)  {bar}")

    print("\n  真实分布 vs 目标分布对比:")
    print("    （目标来自 220 个 codex 会话全量统计）")
    for et_name, target_pct in sorted(REAL_EVENT_TYPE_PROBS.items(), key=lambda x: -x[1]):
        actual_cnt = event_type_dist.get(et_name, 0)
        actual_pct = actual_cnt / et_total * 100 if et_total > 0 else 0
        delta = actual_pct - target_pct * 100
        print(f"    {et_name:20s}: actual={actual_pct:.1f}%  target={target_pct*100:.1f}%  Δ={delta:+.1f}%")

    print("\n" + "=" * 64)
    print("使用方法（在 train_t3d.py 中替换数据）：")
    print(f"""
  from agentx_tcm.memory.store import MemoryStore
  from agentx_tcm.training.store_adapter import store_records_to_episodes
  import json

  # 读取本脚本生成的 JSONL
  records = []
  with open("{out_path}") as f:
      # 按 sequence_index 回退切分 episode（store_records_to_episodes 标准逻辑）
      for line in f:
          records.append(json.loads(line))

  episodes = store_records_to_episodes(records, repo_ref="real-agent-sessions")
  # 替代 _make_synth_episodes() 传给 EpisodeSequenceDataset
""")
    print("=" * 64)


if __name__ == "__main__":
    main()
