from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional

from ..config import default_tcm_path
from .data import (
    CodeEvent,
    CodeEventType,
    DataGovernor,
    EpisodeQuality,
    SourceRecord,
    TaskSpec,
    TrainingEpisode,
    TrainingManifest,
    stable_hash,
    stable_id,
)


@dataclass
class CollectorSeed:
    source: str
    source_type: str = "git"
    license_class: str = ""
    split: str = "train"
    max_commits: int = 25
    metadata: Dict[str, Any] = field(default_factory=dict)


@dataclass
class CollectionResult:
    source: str
    episodes: int
    events: int
    manifest_path: str
    errors: List[str] = field(default_factory=list)


class GitInternetDatasetCollector:
    """Collect public git history into TCM training episodes.

    The collector writes only to TCM_DATA_ROOT by default. Network access is
    limited to user-provided git remotes; tests can use local git repositories.
    """

    def __init__(
        self,
        data_governor: DataGovernor,
        output_root: str = "",
        work_root: str = "",
        git_bin: str = "git",
    ):
        self.data_governor = data_governor
        self.output_root = Path(output_root or default_tcm_path("datasets", "internet"))
        self.work_root = Path(work_root or default_tcm_path("collector", "repos"))
        self.git_bin = git_bin
        self.output_root.mkdir(parents=True, exist_ok=True)
        self.work_root.mkdir(parents=True, exist_ok=True)

    def collect(self, seeds: Iterable[CollectorSeed]) -> List[CollectionResult]:
        results = []
        for seed in seeds:
            try:
                results.append(self.collect_seed(seed))
            except Exception as exc:
                results.append(
                    CollectionResult(
                        source=seed.source,
                        episodes=0,
                        events=0,
                        manifest_path="",
                        errors=[str(exc)],
                    )
                )
        return results

    def collect_seed(self, seed: CollectorSeed) -> CollectionResult:
        repo_dir = self._prepare_repo(seed)
        repo_ref = seed.metadata.get("repo_ref") or seed.source
        commit_ids = self._list_commits(repo_dir, seed.max_commits)
        manifest = TrainingManifest(
            dataset_id=stable_id("dataset", seed.source, seed.max_commits, seed.split)
        )

        source_record = SourceRecord(
            source_id=stable_id("src", seed.source),
            source_type=seed.source_type,
            uri=seed.source,
            license_class=seed.license_class,
            collected_at=0.0,
            metadata={"collector": "git_history", **seed.metadata},
        )

        episode_count = 0
        event_count = 0
        for index, commit_id in enumerate(commit_ids):
            episode = self._episode_from_commit(
                repo_dir=repo_dir,
                commit_id=commit_id,
                sequence=index,
                repo_ref=repo_ref,
                source_record=source_record,
                split=seed.split,
                license_class=seed.license_class,
            )
            validation = self.data_governor.validate_episode(episode)
            if validation["valid"]:
                manifest.add_episode(episode)
                episode_count += 1
                event_count += len(episode.events)

        manifest_path = self.output_root / f"manifest_{manifest.dataset_id}.json"
        manifest_path.write_text(
            json.dumps(manifest.to_dict(), indent=2, ensure_ascii=False),
            encoding="utf-8",
        )
        return CollectionResult(
            source=seed.source,
            episodes=episode_count,
            events=event_count,
            manifest_path=str(manifest_path),
        )

    def _prepare_repo(self, seed: CollectorSeed) -> Path:
        source_path = Path(seed.source).expanduser()
        if source_path.exists():
            return source_path.resolve()

        repo_dir = self.work_root / self._safe_slug(seed.source)
        if repo_dir.exists():
            self._run_git(["fetch", "--all", "--prune"], cwd=repo_dir)
            return repo_dir

        clone_cmd = ["clone", "--depth", str(max(seed.max_commits, 1)), seed.source, str(repo_dir)]
        self._run_git(clone_cmd, cwd=self.work_root)
        return repo_dir

    def _list_commits(self, repo_dir: Path, max_commits: int) -> List[str]:
        output = self._run_git(
            ["log", f"--max-count={max_commits}", "--format=%H"],
            cwd=repo_dir,
        )
        return [line.strip() for line in output.splitlines() if line.strip()]

    def _episode_from_commit(
        self,
        repo_dir: Path,
        commit_id: str,
        sequence: int,
        repo_ref: str,
        source_record: SourceRecord,
        split: str,
        license_class: str,
    ) -> TrainingEpisode:
        title = self._run_git(["show", "-s", "--format=%s", commit_id], cwd=repo_dir).strip()
        body = self._run_git(["show", "-s", "--format=%b", commit_id], cwd=repo_dir).strip()
        diff = self._run_git(["show", "--format=", "--find-renames", "--find-copies", commit_id], cwd=repo_dir)
        files = self._run_git(["diff-tree", "--no-commit-id", "--name-only", "-r", commit_id], cwd=repo_dir)
        file_list = [line.strip() for line in files.splitlines() if line.strip()]

        episode_id = stable_id("ep", repo_ref, commit_id)
        task = TaskSpec(
            task_id=stable_id("task", repo_ref, commit_id, title),
            goal_text=title or f"Commit {commit_id[:12]}",
            constraints=body,
            source_ref=commit_id,
            labels={"files": file_list},
        )
        events = [
            CodeEvent(
                code_event_id=stable_id("ce", episode_id, "requirement", commit_id),
                episode_id=episode_id,
                event_type=CodeEventType.REQUIREMENT,
                occurred_at=float(sequence),
                sequence_index=0,
                actor="git_author",
                target_ref=commit_id,
                content_ref=(title + "\n" + body).strip()[:500],
                split=split,
                source_id=source_record.source_id,
            ),
            CodeEvent(
                code_event_id=stable_id("ce", episode_id, "diff", commit_id, stable_hash(diff)),
                episode_id=episode_id,
                event_type=CodeEventType.DIFF,
                occurred_at=float(sequence) + 0.1,
                sequence_index=1,
                actor="git_author",
                target_ref=",".join(file_list[:32]),
                content_ref=diff[:500],
                split=split,
                source_id=source_record.source_id,
                metadata={"commit_id": commit_id, "file_count": len(file_list)},
            ),
        ]
        episode = TrainingEpisode(
            training_episode_id=episode_id,
            repo_ref=repo_ref,
            task_source="git_history",
            event_ids="",
            outcome="merged",
            license_class=license_class,
            contamination_status="unchecked",
            reproducibility_status="unchecked",
            source=source_record,
            task=task,
            split=split,
            events=events,
            quality=EpisodeQuality(label_reliability=0.4, reproducibility_score=0.2),
            metadata={"commit_id": commit_id, "collector": "git_history"},
        )
        episode.refresh()
        return episode

    def _run_git(self, args: List[str], cwd: Path) -> str:
        proc = subprocess.run(
            [self.git_bin, *args],
            cwd=str(cwd),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.strip() or f"git {' '.join(args)} failed")
        return proc.stdout

    def _safe_slug(self, source: str) -> str:
        compact = re.sub(r"[^A-Za-z0-9_.-]+", "_", source.strip()).strip("_")
        return compact[-96:] or stable_id("repo", source)


def load_seeds(path: str) -> List[CollectorSeed]:
    payload = json.loads(Path(path).read_text(encoding="utf-8"))
    items = payload.get("seeds", payload if isinstance(payload, list) else [])
    return [CollectorSeed(**item) for item in items]


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Collect public git data into TCM training manifests.")
    parser.add_argument("--seeds", required=True, help="JSON file containing git source seeds.")
    parser.add_argument("--output-root", default="", help="Defaults to $TCM_DATA_ROOT/datasets/internet.")
    parser.add_argument("--work-root", default="", help="Defaults to $TCM_DATA_ROOT/collector/repos.")
    args = parser.parse_args(argv)

    from ..config import DataGovernanceConfig

    collector = GitInternetDatasetCollector(
        DataGovernor(DataGovernanceConfig()),
        output_root=args.output_root,
        work_root=args.work_root,
    )
    results = collector.collect(load_seeds(args.seeds))
    print(json.dumps([result.__dict__ for result in results], indent=2, ensure_ascii=False))
    return 1 if any(result.errors for result in results) else 0


if __name__ == "__main__":
    raise SystemExit(main())
