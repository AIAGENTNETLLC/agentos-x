"""wm_adapter.py — working-memory markdown → TCM TrainingEpisode JSONL

解析 WORKING_MEMORY_DIR（或 --wm-dir）下的 markdown，
按段落切分为 episode，每个 episode 对应一个顶级 ## 或 ### 段落。
输出 MemoryStore 兼容格式（可由 store_adapter.load_episodes_from_jsonl 直接加载）。

映射规则：
  ## / ### 标题           → REQUIREMENT event（任务规格）
  正文段落文字             → OBSERVATION event（工程观察）
  含 commit sha(7-40 hex) → DIFF event
  含验证通过关键词          → REVIEW event
    关键词：验证通过 / 真链通 / PASS / exit=0 / exit:0 / all.*pass / 全绿 / ✅ / SUCCESS

用法：
  python scripts/wm_adapter.py [--wm-dir /path/to/working-memory] [--output /tmp/tcm_wm_episodes.jsonl]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import time
from pathlib import Path
from typing import Dict, List, Optional, Tuple

DEFAULT_WM_DIR = os.environ.get("WORKING_MEMORY_DIR", "working-memory")
DEFAULT_OUTPUT = "/tmp/tcm_wm_episodes.jsonl"

# commit sha 正则：7-40 hex（排除常见误中：颜色 hex #1B7A8C 等）
_COMMIT_RE = re.compile(r"\b([0-9a-f]{7,40})\b")
# 验证通过关键词
_REVIEW_PASS_RE = re.compile(
    r"(验证通过|真链通|PASS|exit[=:]0|all.*pass|全绿|✅|SUCCESS|已通过|测试通过|真机通|smoke.*pass|smoke.*ok)",
    re.IGNORECASE,
)
# markdown 标题（## 或 ###，不含更浅的 # 避免整文件标题）
_HEADING_RE = re.compile(r"^(#{2,3})\s+(.+)$")
# 去除 markdown 格式
_MD_INLINE_RE = re.compile(r"(`[^`]*`|\*\*[^*]*\*\*|\*[^*]*\*|~~[^~]*~~|\[[^\]]*\]\([^)]*\))")


def _stable_id(prefix: str, *parts, length: int = 16) -> str:
    payload = json.dumps(list(parts), sort_keys=True, separators=(",", ":")).encode("utf-8")
    return f"{prefix}_{hashlib.sha256(payload).hexdigest()[:length]}"


def _clean_md(text: str) -> str:
    """去除常见 markdown 行内标记，保留纯文本。"""
    text = _MD_INLINE_RE.sub(lambda m: m.group(0).strip("`*~[]()"), text)
    return text.strip()


def _is_meaningful(text: str, min_chars: int = 20) -> bool:
    """过滤过短或纯标点行。"""
    stripped = text.strip()
    if len(stripped) < min_chars:
        return False
    # 纯 markdown 分隔线
    if re.match(r"^[-*_]{3,}$", stripped):
        return False
    return True


def _detect_commit_sha(line: str) -> Optional[str]:
    """从行中提取 git commit sha（7-40 hex）。跳过 #RRGGBB 颜色。"""
    # 避免误中 URL fragment、颜色代码等
    clean = re.sub(r"#[0-9a-fA-F]{3,8}", "", line)  # 去颜色
    clean = re.sub(r"https?://\S+", "", clean)        # 去 URL
    matches = _COMMIT_RE.findall(clean)
    # 过滤纯全 0/全 f（占位符）
    valid = [m for m in matches if len(set(m)) > 2 and m not in ("0000000", "fffffff")]
    return valid[0] if valid else None


# ---------------------------------------------------------------------------
# 解析单个 .md 文件 → 段落列表
# ---------------------------------------------------------------------------

def parse_wm_file(filepath: Path) -> List[Tuple[str, List[str]]]:
    """按 ## / ### 标题切分文件，返回 [(heading, [line...]), ...]。

    顶部（第一个 ## 之前）的内容归入 (filename_stem, [...]) 作为第零段。
    """
    lines = filepath.read_text(encoding="utf-8").splitlines()
    sections: List[Tuple[str, List[str]]] = []
    current_heading = filepath.stem  # 文件名作默认标题
    current_lines: List[str] = []

    for line in lines:
        m = _HEADING_RE.match(line)
        if m:
            # 保存上一段（若有内容）
            if current_lines:
                sections.append((current_heading, current_lines))
            current_heading = m.group(2).strip()
            current_lines = []
        else:
            current_lines.append(line)

    if current_lines:
        sections.append((current_heading, current_lines))

    return sections


# ---------------------------------------------------------------------------
# 段落 → records
# ---------------------------------------------------------------------------

def section_to_records(
    heading: str,
    lines: List[str],
    file_stem: str,
    episode_offset: int,
) -> List[Dict]:
    """将一个 ## 段落转为 MemoryStore record 列表。

    返回空列表时调用方跳过（段落无实质内容）。
    """
    records: List[Dict] = []
    seq_idx = 0

    def _make(event_type: str, content: str, actor: str = "agent", value_signal: float = 0.5) -> Dict:
        nonlocal seq_idx
        rec = {
            "event_id": _stable_id("wmev", file_stem, episode_offset, seq_idx, content[:64]),
            "event_type": event_type,
            "occurred_at": time.time(),
            "sequence_index": seq_idx,
            "actor": actor,
            "target_ref": f"wm:{file_stem}",
            "content": content,
            "uncertainty": 0.1,
            "value_signal": value_signal,
        }
        seq_idx += 1
        return rec

    # REQUIREMENT — 标题作为任务规格（过滤过短或通用占位标题）
    clean_heading = _clean_md(heading)
    _BOILERPLATE_HEADINGS = {
        "验证", "验证结果", "本轮变更", "本轮处理", "边界 / 下一步",
        "输入 / 边界", "收件", "scope", "actions", "verification",
        "阻塞 / 风险", "下一步", "完成", "备注", "notes", "todo",
        "当前状态", "状态", "summary", "背景", "结论",
    }
    if clean_heading and len(clean_heading) >= 8 and clean_heading.lower() not in _BOILERPLATE_HEADINGS:
        records.append(_make("REQUIREMENT", clean_heading, actor="agent", value_signal=0.5))

    # 遍历正文行，提取 OBSERVATION / DIFF / REVIEW
    para_buf: List[str] = []

    def _flush_para():
        nonlocal para_buf
        text = _clean_md(" ".join(para_buf).strip())
        para_buf = []
        if not _is_meaningful(text):
            return
        # REVIEW 检测
        if _REVIEW_PASS_RE.search(text):
            records.append(_make("REVIEW", text[:1500], actor="agent", value_signal=0.9))
            return
        # DIFF 检测（优先于普通 OBSERVATION）
        sha = _detect_commit_sha(text)
        if sha:
            records.append(_make("DIFF", text[:1500], actor="agent", value_signal=0.8))
            return
        # 普通 OBSERVATION
        records.append(_make("OBSERVATION", text[:1500], actor="agent", value_signal=0.4))

    for line in lines:
        stripped = line.strip()
        # 空行 = 段落分隔
        if not stripped:
            _flush_para()
            continue
        # 跳过纯 markdown 分隔符
        if re.match(r"^[-*_]{3,}$", stripped):
            _flush_para()
            continue
        # 跳过纯代码块标记（但保留内容行）
        if stripped.startswith("```"):
            _flush_para()
            continue
        para_buf.append(stripped)

    _flush_para()  # 收尾最后段落

    return records


# ---------------------------------------------------------------------------
# 主入口
# ---------------------------------------------------------------------------

def run(wm_dir: str = DEFAULT_WM_DIR, output_path: str = DEFAULT_OUTPUT) -> Dict:
    wm_path = Path(wm_dir)
    md_files = sorted(wm_path.glob("*.md"))
    print(f"[wm_adapter] 扫描 {wm_dir}，找到 {len(md_files)} 个 .md 文件")

    all_records: List[Dict] = []
    episode_count = 0
    episode_offset = 0

    for md_file in md_files:
        sections = parse_wm_file(md_file)
        file_episodes = 0
        for heading, lines in sections:
            recs = section_to_records(heading, lines, md_file.stem, episode_offset)
            if len(recs) < 2:
                # 跳过内容太少的段落（不值得作为独立 episode）
                continue
            # 每个段落作为独立 episode：sequence_index 从 0 开始（store_adapter 按回退切 episode）
            # 不同 episode 之间用负数/重置 sequence_index 触发切割（第一条总是 seq=0）
            all_records.extend(recs)
            episode_count += 1
            episode_offset += len(recs)
            file_episodes += 1
        if file_episodes:
            print(f"  {md_file.name}: {file_episodes} episodes")

    # 写入 JSONL
    with open(output_path, "w", encoding="utf-8") as fh:
        for rec in all_records:
            fh.write(json.dumps(rec, ensure_ascii=False) + "\n")

    print(f"[wm_adapter] 写入 {len(all_records)} records，{episode_count} episodes → {output_path}")
    return {"episodes": episode_count, "records": len(all_records), "output": output_path}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="working-memory markdown → TCM JSONL")
    parser.add_argument("--wm-dir", default=DEFAULT_WM_DIR, help="working-memory 目录")
    parser.add_argument("--output", default=DEFAULT_OUTPUT, help="输出 JSONL 路径")
    args = parser.parse_args()
    result = run(wm_dir=args.wm_dir, output_path=args.output)
    print(json.dumps(result, ensure_ascii=False, indent=2))
