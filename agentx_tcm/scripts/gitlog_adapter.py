"""gitlog_adapter.py — monorepo git log → TCM TrainingEpisode JSONL

拉取仓库 git commit 历史 → episode（默认当前目录，可用 AGENTOS_MONOREPO 覆盖）。

映射规则（每 commit → 1 episode）:
  commit title（subject）         → seq=0  REQUIREMENT event (actor=commit author email)
  commit body（message 正文，若有）→ seq=1  OBSERVATION event
  变更文件列表（git diff-tree）    → seq=2+ DIFF event（content=文件列表）

event_type ∈ CodeEventType: REQUIREMENT / OBSERVATION / DIFF / REVIEW / COMMAND / TEST / COMPILE

用法:
  python scripts/gitlog_adapter.py [--repo /path/to/repo] [--max-count 600]
                                    [--output /tmp/tcm_gitlog_episodes.jsonl]

合并到 tcm_real_episodes.jsonl:
  python scripts/gitlog_adapter.py --merge /tmp/tcm_real_episodes.jsonl
                                   --output /tmp/tcm_real_plus.jsonl
"""

from __future__ import annotations

import argparse
import os
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Dict, List, Optional, Tuple

DEFAULT_REPO = os.environ.get("AGENTOS_MONOREPO", ".")
DEFAULT_OUTPUT = "/tmp/tcm_gitlog_episodes.jsonl"
DEFAULT_MAX_COUNT = 600

# ---------------------------------------------------------------------------
# 工具
# ---------------------------------------------------------------------------

def _stable_id(prefix: str, *parts, length: int = 16) -> str:
    payload = json.dumps(list(parts), sort_keys=True, separators=(",", ":")).encode("utf-8")
    return f"{prefix}_{hashlib.sha256(payload).hexdigest()[:length]}"


# ---------------------------------------------------------------------------
# commit title → 语义分类（辅助 event_type 决策）
# ---------------------------------------------------------------------------

# 常见 conventional-commit 前缀 → DIFF/REVIEW/COMMAND
_DIFF_PREFIXES = re.compile(r"^(feat|fix|refactor|perf|build|chore)\b", re.IGNORECASE)
_REVIEW_PREFIXES = re.compile(r"^(docs|test|ci|style|revert|release|bump)\b", re.IGNORECASE)
_COMPILE_PREFIXES = re.compile(r"^(build|ci|chore)\b", re.IGNORECASE)
_TEST_PREFIXES = re.compile(r"^(test|fix)\b", re.IGNORECASE)


def _infer_type_from_title(title: str) -> str:
    """根据 commit title 推断 event_type（用于 REQUIREMENT 之后的辅助事件）。"""
    if _DIFF_PREFIXES.match(title):
        return "DIFF"
    if _REVIEW_PREFIXES.match(title):
        return "REVIEW"
    return "REQUIREMENT"


# ---------------------------------------------------------------------------
# git log 拉取
# ---------------------------------------------------------------------------

def _run_git(args: List[str], cwd: str, timeout: int = 60) -> str:
    """在 cwd 下运行 git 命令，返回 stdout 字符串；失败则返回空串。"""
    try:
        result = subprocess.run(
            ["git"] + args,
            cwd=cwd,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        if result.returncode != 0:
            print(f"  [gitlog_adapter] git {' '.join(args[:3])}... rc={result.returncode}: {result.stderr[:120]}")
            return ""
        return result.stdout
    except Exception as exc:
        print(f"  [gitlog_adapter] git error: {exc}")
        return ""


# Git log separator（不太可能出现在 commit message 里的占位符）
_LOG_SEP = "---GITLOG_RECORD_SEP---"
_FIELD_SEP = "\x1f"  # ASCII unit separator


def fetch_commits(repo: str, max_count: int = DEFAULT_MAX_COUNT) -> List[Dict]:
    """拉取最近 max_count 个 commits，返回结构化列表。

    每条: {sha, author_email, timestamp_iso, subject, body}
    """
    # format: sha \x1f email \x1f iso8601 \x1f subject \x1f body --- SEP ---
    fmt = f"%H{_FIELD_SEP}%ae{_FIELD_SEP}%aI{_FIELD_SEP}%s{_FIELD_SEP}%b{_LOG_SEP}"
    raw = _run_git(
        ["log", f"--max-count={max_count}", f"--format={fmt}"],
        cwd=repo,
    )
    if not raw.strip():
        return []

    commits = []
    for block in raw.split(_LOG_SEP):
        block = block.strip()
        if not block:
            continue
        parts = block.split(_FIELD_SEP, 4)
        if len(parts) < 4:
            continue
        sha = parts[0].strip()
        email = parts[1].strip() or "unknown@repo"
        ts = parts[2].strip()
        subject = parts[3].strip()
        body = parts[4].strip() if len(parts) > 4 else ""
        if not sha or not subject:
            continue
        commits.append({
            "sha": sha,
            "author_email": email,
            "timestamp_iso": ts,
            "subject": subject,
            "body": body,
        })
    return commits


def fetch_changed_files(sha: str, repo: str) -> List[str]:
    """返回 commit 变更的文件列表（--name-only）。"""
    raw = _run_git(
        ["diff-tree", "--no-commit-id", "-r", "--name-only", sha],
        cwd=repo,
    )
    files = [f.strip() for f in raw.splitlines() if f.strip()]
    return files


# ---------------------------------------------------------------------------
# commit → records
# ---------------------------------------------------------------------------

def commit_to_records(commit: Dict, changed_files: List[str]) -> List[Dict]:
    """将单个 commit 映射为 MemoryStore record 列表（同 store_adapter 期望格式）。

    record 字段:
        event_id, event_type, occurred_at, sequence_index,
        actor, target_ref, content, uncertainty, value_signal
    """
    sha = commit["sha"]
    email = commit["author_email"]
    ts_iso = commit["timestamp_iso"]
    subject = commit["subject"]
    body = commit.get("body", "").strip()

    # occurred_at: 优先从 ISO 8601 解析为 Unix timestamp（秒）
    occurred_at: float
    try:
        import datetime
        dt = datetime.datetime.fromisoformat(ts_iso)
        occurred_at = dt.timestamp()
    except Exception:
        import time
        occurred_at = time.time()

    records: List[Dict] = []
    seq_idx = 0

    def _make(event_type: str, content: str, value_signal: float = 0.5) -> Dict:
        nonlocal seq_idx
        rec = {
            "event_id": _stable_id("gev", sha, seq_idx, content[:64]),
            "event_type": event_type,
            "occurred_at": occurred_at,
            "sequence_index": seq_idx,
            "actor": email,
            "target_ref": sha[:16],
            "content": content,
            "uncertainty": 0.0,
            "value_signal": value_signal,
        }
        seq_idx += 1
        return rec

    # seq=0: REQUIREMENT — commit subject = 任务规格
    records.append(_make("REQUIREMENT", subject, value_signal=0.5))

    # seq=1: OBSERVATION — commit body（若有实质内容）
    if body and len(body) >= 10:
        records.append(_make("OBSERVATION", body[:2000], value_signal=0.4))

    # DIFF — 变更文件列表（若有）
    if changed_files:
        # 按类型分组以减少冗余，最多列 60 个文件
        files_str = "\n".join(changed_files[:60])
        records.append(_make("DIFF", files_str, value_signal=0.7))

    return records


# ---------------------------------------------------------------------------
# 全仓处理
# ---------------------------------------------------------------------------

def run_gitlog(
    repo: str = DEFAULT_REPO,
    max_count: int = DEFAULT_MAX_COUNT,
    output_path: str = DEFAULT_OUTPUT,
) -> Dict:
    print(f"[gitlog_adapter] 拉取 {repo} git log（max-count={max_count}）...")
    commits = fetch_commits(repo=repo, max_count=max_count)
    print(f"[gitlog_adapter] 拿到 {len(commits)} 个 commits")

    all_records: List[Dict] = []
    episode_count = 0
    skipped = 0

    for i, commit in enumerate(commits):
        sha = commit["sha"]
        # 拉变更文件（允许失败 → 空列表）
        changed_files = fetch_changed_files(sha=sha, repo=repo)
        records = commit_to_records(commit, changed_files)
        if not records:
            skipped += 1
            continue
        all_records.extend(records)
        episode_count += 1

        if (i + 1) % 100 == 0:
            print(f"  ... 已处理 {i + 1}/{len(commits)} commits")

    with open(output_path, "w", encoding="utf-8") as fh:
        for rec in all_records:
            fh.write(json.dumps(rec, ensure_ascii=False) + "\n")

    print(f"[gitlog_adapter] 写入 {len(all_records)} records，{episode_count} episodes → {output_path}")
    if skipped:
        print(f"  （跳过 {skipped} 个空 commit）")
    return {
        "episodes": episode_count,
        "records": len(all_records),
        "output": output_path,
    }


# ---------------------------------------------------------------------------
# 合并两个 JSONL
# ---------------------------------------------------------------------------

def merge_jsonl(base_path: str, extra_path: str, output_path: str) -> Dict:
    """合并 base_path + extra_path → output_path，去除 event_id 重复行。"""
    seen_ids: set = set()
    all_records: List[str] = []

    for src in [base_path, extra_path]:
        p = Path(src)
        if not p.exists():
            print(f"  [merge] 跳过不存在的文件: {src}")
            continue
        count_before = len(all_records)
        with open(src, encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    rec = json.loads(line)
                    eid = rec.get("event_id", "")
                    if eid and eid in seen_ids:
                        continue
                    if eid:
                        seen_ids.add(eid)
                    all_records.append(line)
                except json.JSONDecodeError:
                    continue
        added = len(all_records) - count_before
        print(f"  [merge] {src}: 读入 {added} records")

    with open(output_path, "w", encoding="utf-8") as fh:
        for line in all_records:
            fh.write(line + "\n")

    print(f"[merge] 合并完成 → {output_path}，共 {len(all_records)} records")
    return {"merged_records": len(all_records), "output": output_path}


# ---------------------------------------------------------------------------
# 唯一率分析
# ---------------------------------------------------------------------------

def analyze_uniqueness(jsonl_path: str, top_n: int = 5) -> Dict:
    """统计 content 字段唯一率 + top 重复模式。"""
    contents: List[str] = []
    episodes_by_seq: Dict[str, int] = {}  # target_ref → episode 数量代理

    with open(jsonl_path, encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                rec = json.loads(line)
                c = rec.get("content", "")
                if c:
                    contents.append(c)
                # episode 粗估：按 target_ref 分组
                tr = rec.get("target_ref", "")
                if tr:
                    episodes_by_seq[tr] = episodes_by_seq.get(tr, 0) + 1
            except json.JSONDecodeError:
                continue

    total = len(contents)
    unique = len(set(contents))
    unique_rate = unique / total if total else 0.0

    # top 重复（出现 >= 2 次的 content 前缀）
    from collections import Counter
    prefix_counter: Counter = Counter()
    for c in contents:
        prefix_counter[c[:80]] += 1
    top_repeat = [(p, cnt) for p, cnt in prefix_counter.most_common(top_n) if cnt >= 2]

    # episode 数粗估（每个 target_ref 作为一个 episode）
    episode_estimate = len(episodes_by_seq)

    return {
        "total_records": total,
        "unique_contents": unique,
        "unique_rate": round(unique_rate * 100, 2),
        "episode_estimate": episode_estimate,
        "top_repeat": top_repeat,
    }


# ---------------------------------------------------------------------------
# 主入口
# ---------------------------------------------------------------------------

def main() -> None:
    parser = argparse.ArgumentParser(description="monorepo git log → TCM JSONL")
    parser.add_argument("--repo", default=DEFAULT_REPO, help="git 仓库根目录")
    parser.add_argument("--max-count", type=int, default=DEFAULT_MAX_COUNT, help="最多拉取 commit 数（默认 600）")
    parser.add_argument("--output", default=DEFAULT_OUTPUT, help="gitlog episode 输出路径")
    parser.add_argument(
        "--merge",
        default=None,
        help="若指定，将此文件（已有 episodes JSONL）与 gitlog output 合并",
    )
    parser.add_argument(
        "--merged-output",
        default="/tmp/tcm_real_plus.jsonl",
        help="合并后输出路径（与 --merge 配合使用）",
    )
    parser.add_argument("--analyze", action="store_true", help="分析输出文件的 content 唯一率")
    args = parser.parse_args()

    # 1. 生成 gitlog episodes
    gitlog_result = run_gitlog(
        repo=args.repo,
        max_count=args.max_count,
        output_path=args.output,
    )

    # 2. 合并（可选）
    if args.merge:
        merge_result = merge_jsonl(
            base_path=args.merge,
            extra_path=args.output,
            output_path=args.merged_output,
        )
        print(json.dumps(merge_result, ensure_ascii=False, indent=2))

        # 3. 分析合并后文件
        analysis_target = args.merged_output
    else:
        analysis_target = args.output

    if args.analyze or args.merge:
        print(f"\n[analyze] 分析 {analysis_target} ...")
        stats = analyze_uniqueness(analysis_target)
        print(json.dumps(stats, ensure_ascii=False, indent=2))

    # 最终汇总
    print("\n=== gitlog_adapter 汇总 ===")
    print(json.dumps(gitlog_result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
