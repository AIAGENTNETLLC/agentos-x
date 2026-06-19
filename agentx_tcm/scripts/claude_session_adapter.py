"""claude_session_adapter.py — Claude Code 本机会话 transcript → TCM TrainingEpisode JSONL

从 ~/.claude/projects/-Users-kentlee-project/*.jsonl 解析真实 agent 认知数据，
转换为 MemoryStore 兼容格式（store_adapter.load_episodes_from_jsonl 可直接加载）。

Schema 映射：
  user message (string content)           → REQUIREMENT  (actor=user)
  assistant text block                    → OBSERVATION  (actor=assistant)
  assistant thinking block                → OBSERVATION  (actor=assistant, target_ref=thinking)
  assistant tool_use block                → COMMAND      (actor=assistant, target_ref=tool名)
  user tool_result block                  → OBSERVATION  (actor=tool, target_ref=tool名)
  assistant final text (末尾文本块)        → REVIEW       (actor=assistant)

episode 切分：一个会话 = 一个 episode，若 event 数 > 50 则按 50 切多段。

脱敏：正则掩码敏感内容（密钥/token/password/api_key/secret/BEGIN PRIVATE KEY/Bearer/secrets/ 路径）。

用法：
  python scripts/claude_session_adapter.py [--output /tmp/tcm_claude_sessions.jsonl] [--max-sessions 300]
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import json
import os
import random
import re
import sys
import uuid
from typing import Any, Dict, List, Optional, Tuple

DEFAULT_INPUT_GLOB = os.path.expanduser(
    "~/.claude/projects/-Users-kentlee-project/*.jsonl"
)
DEFAULT_OUTPUT = "/tmp/tcm_claude_sessions.jsonl"
MAX_SESSIONS_DEFAULT = 300  # 取前N个会话（按文件大小降序，优先信息量大的）
MAX_EVENTS_PER_EPISODE = 50  # 超过则切段
MAX_CONTENT_LEN = 200        # tool result / 文本截断长度

# ---------------------------------------------------------------------------
# 脱敏正则（编译一次）
# ---------------------------------------------------------------------------
_REDACT_PATTERNS = [
    # JWT / Bearer token
    re.compile(r'Bearer\s+[A-Za-z0-9\-_=]+\.[A-Za-z0-9\-_=]+\.[A-Za-z0-9\-_.+/=]*', re.IGNORECASE),
    # API key patterns
    re.compile(r'(?:api[_\-]?key|apikey)\s*[:=]\s*\S+', re.IGNORECASE),
    # password / secret / token assignments
    re.compile(r'(?:password|passwd|secret|token|credential)\s*[:=]\s*\S+', re.IGNORECASE),
    # PEM private key blocks
    re.compile(r'-----BEGIN[^\n]*PRIVATE[^\n]*KEY-----.*?-----END[^\n]*KEY-----', re.DOTALL | re.IGNORECASE),
    # secrets/ 路径内的内容（仅掩码路径后跟随的内容字符串）
    re.compile(r'secrets/[^\s\'">\]]+', re.IGNORECASE),
    # hex-looking 40+ char strings that look like tokens/hashes
    re.compile(r'(?<![a-fA-F0-9])[a-fA-F0-9]{40,}(?![a-fA-F0-9])'),
    # base64-encoded looking secrets (long sequences)
    re.compile(r'[A-Za-z0-9+/]{60,}={0,2}'),
    # AWS-style keys
    re.compile(r'(?:AKIA|ASIA)[A-Z0-9]{16,}'),
]

_redaction_count = 0  # global counter


def redact(text: str) -> Tuple[str, int]:
    """Apply all redaction patterns, return (redacted_text, hit_count)."""
    global _redaction_count
    hits = 0
    for pat in _REDACT_PATTERNS:
        new_text, n = pat.subn("[REDACTED]", text)
        hits += n
        text = new_text
    _redaction_count += hits
    return text, hits


# ---------------------------------------------------------------------------
# 工具函数
# ---------------------------------------------------------------------------
def truncate(text: str, max_len: int = MAX_CONTENT_LEN) -> str:
    if len(text) <= max_len:
        return text
    return text[:max_len] + "…"


def safe_str(v: Any) -> str:
    if v is None:
        return ""
    if isinstance(v, str):
        return v
    if isinstance(v, (dict, list)):
        return json.dumps(v, ensure_ascii=False)
    return str(v)


def extract_text_from_content(content: Any) -> str:
    """Extract text string from message content (string or list of blocks)."""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for block in content:
            if isinstance(block, dict):
                if block.get("type") == "text":
                    parts.append(block.get("text", ""))
                elif block.get("type") == "thinking":
                    parts.append(block.get("thinking", ""))
        return " ".join(p for p in parts if p)
    return ""


# ---------------------------------------------------------------------------
# 事件生成
# ---------------------------------------------------------------------------
def make_event(
    event_id: str,
    event_type: str,
    sequence_index: int,
    actor: str,
    content: str,
    occurred_at: Optional[str],
    target_ref: Optional[str] = None,
) -> Dict:
    content_r, _ = redact(content)
    return {
        "event_id": event_id,
        "event_type": event_type,
        "occurred_at": occurred_at or "2026-01-01T00:00:00Z",
        "sequence_index": sequence_index,
        "actor": actor,
        "target_ref": target_ref or "",
        "content": truncate(content_r, MAX_CONTENT_LEN),
        "uncertainty": 0.0,
        "value_signal": 0.0,
    }


def session_to_events(session_id: str, messages: List[Dict]) -> List[Dict]:
    """Convert ordered messages (user/assistant) to a flat list of events."""
    events: List[Dict] = []
    seq = 0

    for msg in messages:
        mtype = msg.get("type")
        timestamp = msg.get("timestamp")

        if mtype == "user":
            content = msg.get("message", {}).get("content", "")
            if isinstance(content, str) and content.strip():
                # Simple user text prompt → REQUIREMENT
                events.append(make_event(
                    event_id=str(uuid.uuid4()),
                    event_type="REQUIREMENT",
                    sequence_index=seq,
                    actor="user",
                    content=truncate(safe_str(content)),
                    occurred_at=timestamp,
                ))
                seq += 1
            elif isinstance(content, list):
                # Could have tool_result blocks mixed with text
                has_tool_result = any(
                    isinstance(b, dict) and b.get("type") == "tool_result"
                    for b in content
                )
                has_text = any(
                    isinstance(b, dict) and b.get("type") == "text"
                    for b in content
                )
                # User text parts → REQUIREMENT
                for block in content:
                    if not isinstance(block, dict):
                        continue
                    if block.get("type") == "text":
                        t = block.get("text", "").strip()
                        if t:
                            events.append(make_event(
                                event_id=str(uuid.uuid4()),
                                event_type="REQUIREMENT",
                                sequence_index=seq,
                                actor="user",
                                content=truncate(t),
                                occurred_at=timestamp,
                            ))
                            seq += 1
                    elif block.get("type") == "tool_result":
                        # Tool result → OBSERVATION from tool
                        tool_content = block.get("content", "")
                        if isinstance(tool_content, list):
                            tool_content = " ".join(
                                b.get("text", "") for b in tool_content
                                if isinstance(b, dict) and b.get("type") == "text"
                            )
                        tool_content = safe_str(tool_content).strip()
                        if tool_content:
                            events.append(make_event(
                                event_id=str(uuid.uuid4()),
                                event_type="OBSERVATION",
                                sequence_index=seq,
                                actor="tool",
                                content=truncate(tool_content),
                                occurred_at=timestamp,
                                target_ref=block.get("tool_use_id", "tool")[:40],
                            ))
                            seq += 1

        elif mtype == "assistant":
            content_blocks = msg.get("message", {}).get("content", [])
            if not isinstance(content_blocks, list):
                continue

            # Separate blocks by type
            text_blocks = [b for b in content_blocks if isinstance(b, dict) and b.get("type") == "text"]
            thinking_blocks = [b for b in content_blocks if isinstance(b, dict) and b.get("type") == "thinking"]
            tool_use_blocks = [b for b in content_blocks if isinstance(b, dict) and b.get("type") == "tool_use"]

            # Thinking → OBSERVATION (reasoning trace)
            for tb in thinking_blocks:
                thinking_text = tb.get("thinking", "").strip()
                if thinking_text and len(thinking_text) > 10:
                    events.append(make_event(
                        event_id=str(uuid.uuid4()),
                        event_type="OBSERVATION",
                        sequence_index=seq,
                        actor="assistant",
                        content=truncate(thinking_text),
                        occurred_at=timestamp,
                        target_ref="thinking",
                    ))
                    seq += 1

            # Tool use → COMMAND
            for tu in tool_use_blocks:
                tool_name = tu.get("name", "unknown")
                inp = tu.get("input", {})
                # Build a meaningful content summary from input
                if tool_name in ("Bash", "bash"):
                    cmd = inp.get("command", "")
                    desc = inp.get("description", "")
                    content_str = f"{tool_name}: {desc or truncate(cmd, 100)}"
                elif tool_name in ("Read", "Edit", "Write"):
                    fp = inp.get("file_path", inp.get("path", ""))
                    content_str = f"{tool_name}: {fp}"
                else:
                    content_str = f"{tool_name}: {truncate(safe_str(inp), 100)}"
                events.append(make_event(
                    event_id=str(uuid.uuid4()),
                    event_type="COMMAND",
                    sequence_index=seq,
                    actor="assistant",
                    content=truncate(content_str),
                    occurred_at=timestamp,
                    target_ref=tool_name,
                ))
                seq += 1

            # Text blocks: last text block in the message = REVIEW if no tool_use follows
            # intermediate text = OBSERVATION
            for i, tb in enumerate(text_blocks):
                text = tb.get("text", "").strip()
                if not text:
                    continue
                is_last = (i == len(text_blocks) - 1)
                is_final_assistant = (not tool_use_blocks) and is_last
                etype = "REVIEW" if is_final_assistant else "OBSERVATION"
                events.append(make_event(
                    event_id=str(uuid.uuid4()),
                    event_type=etype,
                    sequence_index=seq,
                    actor="assistant",
                    content=truncate(text),
                    occurred_at=timestamp,
                ))
                seq += 1

    return events


def chunk_events(events: List[Dict], max_size: int = MAX_EVENTS_PER_EPISODE) -> List[List[Dict]]:
    """Split event list into chunks of at most max_size."""
    if not events:
        return []
    chunks = []
    for i in range(0, len(events), max_size):
        chunk = events[i:i + max_size]
        # Re-index sequence_index within each chunk
        for j, ev in enumerate(chunk):
            ev = dict(ev)
            ev["sequence_index"] = j
            chunk[j] = ev
        chunks.append(chunk)
    return chunks


# ---------------------------------------------------------------------------
# 会话解析
# ---------------------------------------------------------------------------
def parse_session_file(path: str) -> Tuple[str, List[Dict]]:
    """Return (session_id, ordered_messages)."""
    messages = []
    session_id = os.path.basename(path).replace(".jsonl", "")
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            mtype = obj.get("type", "")
            if mtype in ("user", "assistant"):
                messages.append(obj)
    return session_id, messages


# ---------------------------------------------------------------------------
# 主函数
# ---------------------------------------------------------------------------
def main():
    parser = argparse.ArgumentParser(description="Claude session transcript → TCM JSONL")
    parser.add_argument("--output", default=DEFAULT_OUTPUT)
    parser.add_argument("--input-glob", default=DEFAULT_INPUT_GLOB)
    parser.add_argument("--max-sessions", type=int, default=MAX_SESSIONS_DEFAULT)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()

    random.seed(args.seed)

    # Discover files, sort by size desc (larger = more content)
    all_files = sorted(glob.glob(args.input_glob))
    if not all_files:
        print(f"ERROR: no files found matching {args.input_glob}", file=sys.stderr)
        sys.exit(1)

    all_files_sized = sorted(all_files, key=os.path.getsize, reverse=True)
    selected = all_files_sized[: args.max_sessions]
    print(f"Found {len(all_files)} session files. Processing top {len(selected)} by size.")

    total_episodes = 0
    total_records = 0
    event_type_counts: Dict[str, int] = {}
    content_hashes: set = set()
    duplicate_count = 0

    global _redaction_count
    _redaction_count = 0

    with open(args.output, "w", encoding="utf-8") as out_f:
        for file_path in selected:
            try:
                session_id, messages = parse_session_file(file_path)
            except Exception as e:
                print(f"  WARN: failed to parse {file_path}: {e}", file=sys.stderr)
                continue

            if len(messages) < 2:
                continue

            events = session_to_events(session_id, messages)
            if not events:
                continue

            chunks = chunk_events(events, MAX_EVENTS_PER_EPISODE)
            for chunk_idx, chunk in enumerate(chunks):
                episode_id = f"{session_id}_ep{chunk_idx}"
                for event in chunk:
                    # Uniqueness check on content hash
                    h = hashlib.md5(event["content"].encode()).hexdigest()
                    if h in content_hashes:
                        duplicate_count += 1
                    content_hashes.add(h)

                    # Count event types
                    et = event["event_type"]
                    event_type_counts[et] = event_type_counts.get(et, 0) + 1

                    record = dict(event)
                    record["episode_id"] = episode_id
                    out_f.write(json.dumps(record, ensure_ascii=False) + "\n")
                    total_records += 1

                total_episodes += 1

    total_unique = len(content_hashes)
    unique_rate = total_unique / max(total_records, 1)

    print(f"\n=== Claude Session Adapter Results ===")
    print(f"Episodes:          {total_episodes}")
    print(f"Records (events):  {total_records}")
    print(f"Unique content:    {total_unique} ({unique_rate:.1%})")
    print(f"Duplicates:        {duplicate_count}")
    print(f"Redaction hits:    {_redaction_count}")
    print(f"Event type dist:   {event_type_counts}")
    print(f"Output:            {args.output}")

    # Print 3 sample records
    print("\n=== Sample records (3) ===")
    with open(args.output, "r", encoding="utf-8") as f:
        for i, line in enumerate(f):
            if i >= 3:
                break
            rec = json.loads(line)
            print(json.dumps(rec, ensure_ascii=False, indent=2))

    # Write stats to a companion file for the structured output
    stats = {
        "episodes": total_episodes,
        "records": total_records,
        "unique_rate": round(unique_rate, 4),
        "duplicates": duplicate_count,
        "redaction_hits": _redaction_count,
        "event_type_dist": event_type_counts,
        "output": args.output,
    }
    stats_path = args.output.replace(".jsonl", "_stats.json")
    with open(stats_path, "w") as sf:
        json.dump(stats, sf, indent=2)
    print(f"\nStats written to {stats_path}")

    return stats


if __name__ == "__main__":
    main()
