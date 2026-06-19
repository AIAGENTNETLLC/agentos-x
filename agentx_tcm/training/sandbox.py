from __future__ import annotations

import os
import shlex
import shutil
import subprocess
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Union

from ..config import FeedbackSourceType, SandboxConfig
from .data import ExecutionTrace, FeedbackSignal, stable_id


Command = Union[str, Sequence[str]]
_SHELL_METACHARS = frozenset(";|&<>`$\\\n")


@dataclass
class SandboxResult:
    exit_code: int
    stdout: str
    stderr: str
    duration_ms: float
    timed_out: bool
    command: str
    return_code_category: str = "unknown"

    @property
    def passed(self) -> bool:
        return self.exit_code == 0 and not self.timed_out


class SandboxRunner:
    def __init__(self, config: SandboxConfig):
        self.config = config
        os.makedirs(config.working_dir, exist_ok=True)

    def _command_to_argv(self, command: Command) -> Optional[List[str]]:
        if isinstance(command, str):
            if any(char in command for char in _SHELL_METACHARS):
                return None
            try:
                return shlex.split(command)
            except ValueError:
                return None
        return [str(part) for part in command]

    def _validate_argv(self, argv: Sequence[str]) -> bool:
        if not argv:
            return False
        base = os.path.basename(argv[0])
        if base not in self.config.allowed_commands:
            return False
        return all(not any(char in part for char in _SHELL_METACHARS) for part in argv[1:])

    def run(self, command: Command, cwd: Optional[str] = None, env: Optional[Dict] = None) -> SandboxResult:
        argv = self._command_to_argv(command)
        command_display = command if isinstance(command, str) else " ".join(shlex.quote(str(part)) for part in command)
        if argv is None or not self._validate_argv(argv):
            return SandboxResult(
                exit_code=-1,
                stdout="",
                stderr=f"Command not allowed: {command_display}",
                duration_ms=0.0,
                timed_out=False,
                command=command_display,
                return_code_category="disallowed",
            )

        work_dir = cwd or self.config.working_dir
        run_env = os.environ.copy()
        if env:
            run_env.update(env)

        start = time.monotonic()
        try:
            proc = subprocess.run(
                argv,
                shell=False,
                cwd=work_dir,
                env=run_env,
                stdout=subprocess.PIPE if self.config.capture_stdout else subprocess.DEVNULL,
                stderr=subprocess.PIPE if self.config.capture_stderr else subprocess.DEVNULL,
                timeout=self.config.timeout_seconds,
                text=True,
            )
            duration_ms = (time.monotonic() - start) * 1000.0
            return SandboxResult(
                exit_code=proc.returncode,
                stdout=proc.stdout if self.config.capture_stdout else "",
                stderr=proc.stderr if self.config.capture_stderr else "",
                duration_ms=duration_ms,
                timed_out=False,
                command=command_display,
                return_code_category=self._categorize_return_code(proc.returncode),
            )
        except subprocess.TimeoutExpired:
            duration_ms = (time.monotonic() - start) * 1000.0
            return SandboxResult(
                exit_code=-1,
                stdout="",
                stderr=f"Timeout after {self.config.timeout_seconds}s",
                duration_ms=duration_ms,
                timed_out=True,
                command=command_display,
                return_code_category="timeout",
            )
        except Exception as e:
            duration_ms = (time.monotonic() - start) * 1000.0
            return SandboxResult(
                exit_code=-1,
                stdout="",
                stderr=str(e),
                duration_ms=duration_ms,
                timed_out=False,
                command=command_display,
                return_code_category="error",
            )

    def _categorize_return_code(self, code: int) -> str:
        if code == 0:
            return "success"
        if code == 1:
            return "test_failure"
        if code == 2:
            return "lint_error"
        if code < 0:
            return "signal"
        return "other"

    def run_compile(self, source_dir: str) -> SandboxResult:
        if os.path.exists(os.path.join(source_dir, "setup.py")) or os.path.exists(
            os.path.join(source_dir, "pyproject.toml")
        ):
            return self.run(["python3", "-m", "compileall", "."], cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "Cargo.toml")):
            return self.run(["cargo", "check"], cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "go.mod")):
            return self.run(["go", "build", "./..."], cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "package.json")):
            return self.run(["npm", "run", "build"], cwd=source_dir)
        return SandboxResult(
            exit_code=-1,
            stdout="",
            stderr="No recognized build system",
            duration_ms=0.0,
            timed_out=False,
            command="compile",
            return_code_category="unknown_build_system",
        )

    def run_tests(self, source_dir: str, test_path: str = "") -> SandboxResult:
        if os.path.exists(os.path.join(source_dir, "pytest.ini")) or os.path.exists(
            os.path.join(source_dir, "pyproject.toml")
        ):
            cmd = ["pytest"]
            if test_path:
                cmd.append(test_path)
            cmd.extend(["-v", "--tb=short"])
            return self.run(cmd, cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "Cargo.toml")):
            return self.run(["cargo", "test"], cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "go.mod")):
            return self.run(["go", "test", "./..."], cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "package.json")):
            return self.run(["npm", "test"], cwd=source_dir)
        return SandboxResult(
            exit_code=-1,
            stdout="",
            stderr="No recognized test system",
            duration_ms=0.0,
            timed_out=False,
            command="test",
            return_code_category="unknown_test_system",
        )

    def run_lint(self, source_dir: str) -> SandboxResult:
        if os.path.exists(os.path.join(source_dir, "ruff.toml")) or os.path.exists(
            os.path.join(source_dir, ".flake8")
        ):
            return self.run(["ruff", "check", "."], cwd=source_dir)
        if os.path.exists(os.path.join(source_dir, "mypy.ini")):
            return self.run(["mypy", "."], cwd=source_dir)
        return self.run(["flake8", "."], cwd=source_dir)

    def run_benchmark(self, source_dir: str, benchmark_cmd: str = "") -> SandboxResult:
        if not benchmark_cmd:
            return SandboxResult(
                exit_code=-1,
                stdout="",
                stderr="No benchmark command specified",
                duration_ms=0.0,
                timed_out=False,
                command="benchmark",
                return_code_category="no_command",
            )
        return self.run(benchmark_cmd, cwd=source_dir)


class PatchEvaluator:
    def __init__(self, sandbox: SandboxRunner):
        self.sandbox = sandbox

    def evaluate_patch(
        self,
        source_dir: str,
        patch_content: str,
        test_path: str = "",
        benchmark_cmd: str = "",
    ) -> Dict[str, Optional[SandboxResult]]:
        results: Dict[str, Optional[SandboxResult]] = {
            "apply": None,
            "compile": None,
            "test": None,
            "lint": None,
            "benchmark": None,
        }

        sandbox_root = Path(self.sandbox.config.working_dir)
        sandbox_root.mkdir(parents=True, exist_ok=True)

        with tempfile.TemporaryDirectory(prefix="patch_", dir=sandbox_root) as tmp_dir:
            work_dir = Path(tmp_dir) / "source"
            shutil.copytree(
                source_dir,
                work_dir,
                ignore=shutil.ignore_patterns(
                    ".git",
                    ".venv",
                    "__pycache__",
                    ".DS_Store",
                    "checkpoints",
                    "runs",
                    "wandb",
                ),
            )
            patch_path = Path(tmp_dir) / "candidate.diff"
            patch_path.write_text(patch_content, encoding="utf-8")

            apply_result = self.sandbox.run(["git", "apply", str(patch_path)], cwd=str(work_dir))
            results["apply"] = apply_result
            if not apply_result.passed:
                return results

            results["compile"] = self.sandbox.run_compile(str(work_dir))
            if results["compile"] is not None and not results["compile"].passed:
                return results

            results["test"] = self.sandbox.run_tests(str(work_dir), test_path)
            results["lint"] = self.sandbox.run_lint(str(work_dir))

            if benchmark_cmd:
                results["benchmark"] = self.sandbox.run_benchmark(str(work_dir), benchmark_cmd)

        return results

    def results_to_feedback(
        self,
        results: Dict,
        episode_id: str,
        target_prediction_id: str = "",
    ) -> List[FeedbackSignal]:
        signals = []
        source_map = {
            "compile": FeedbackSourceType.COMPILE,
            "test": FeedbackSourceType.TEST,
            "lint": FeedbackSourceType.LINT,
            "benchmark": FeedbackSourceType.BENCHMARK,
            "apply": FeedbackSourceType.RUNTIME,
        }

        for key, result in results.items():
            if result is None:
                continue
            source_type = source_map.get(key, FeedbackSourceType.RUNTIME)
            observed = "pass" if result.passed else "fail"
            reliability = 1.0 if not result.timed_out else 0.5

            signals.append(FeedbackSignal(
                feedback_signal_id=stable_id("fs", result.command, result.exit_code, observed),
                episode_id=episode_id,
                source_type=source_type,
                source_ref=result.command,
                observed_value=observed,
                target_prediction_id=target_prediction_id,
                delay_steps=0,
                reliability=reliability,
                noise_notes="timeout" if result.timed_out else "",
            ))

        return signals

    def results_to_execution_traces(
        self,
        results: Dict,
        episode_id: str,
    ) -> List[ExecutionTrace]:
        traces = []
        for key, result in results.items():
            if result is None:
                continue
            traces.append(ExecutionTrace(
                execution_trace_id=stable_id("et", key, result.command, result.exit_code),
                episode_id=episode_id,
                command=result.command,
                exit_code=result.exit_code,
                stdout_ref=result.stdout[:500],
                stderr_ref=result.stderr[:500],
                duration_ms=result.duration_ms,
                failure_signature=result.return_code_category,
                assertion_failures="",
                performance_metrics="",
                environment_ref="",
            ))
        return traces
