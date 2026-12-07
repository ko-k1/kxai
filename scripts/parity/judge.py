"""Judge a parity run by what it produced: the project's files and the answer.

A scenario lists parts; each part holds checks. A part passes when all its
checks pass. The run is PASS when every part passes, FAIL when none does, and
PARTIAL in between. Check kinds:

- `{"answer": [[alt, ...], ...]}`: every group has an alternative (a regular
  expression, case ignored) found in the final answer.
- `{"unchanged": true}`: no project file was added, changed, or removed.
- `{"run": [args], "stdout": "..."}` or `"stdout_re"`: the scenario's binary,
  built once with `cargo build`, prints this (stripped) and exits 0, or the
  check's `"exit"`.
"""

from __future__ import annotations

import hashlib
import re
import subprocess
from dataclasses import dataclass, field
from pathlib import Path

PASS = "PASS"
PARTIAL = "PARTIAL"
FAIL = "FAIL"

# Directories a run's file comparison skips: version control, build output,
# and the state the harnesses keep in a project.
IGNORED_DIRS = frozenset(
    {".git", "target", "__pycache__", ".koteli", ".opencode", ".claude", ".codex", ".pi", ".kilo", ".kilocode"}
)

BUILD_LIMIT_S = 900
RUN_LIMIT_S = 30


@dataclass
class CheckResult:
    check: str
    passed: bool
    detail: str = ""


@dataclass
class PartResult:
    name: str
    checks: list[CheckResult] = field(default_factory=list)

    @property
    def passed(self) -> bool:
        return all(check.passed for check in self.checks)


@dataclass
class Judgement:
    verdict: str
    parts: list[PartResult]
    files_changed: list[str]

    def to_json(self) -> dict:
        return {
            "verdict": self.verdict,
            "files_changed": self.files_changed,
            "parts": [
                {
                    "name": part.name,
                    "passed": part.passed,
                    "checks": [{"check": c.check, "passed": c.passed, "detail": c.detail} for c in part.checks],
                }
                for part in self.parts
            ],
        }


def snapshot(root: Path) -> dict[str, str]:
    """Each project file's SHA-256, by its path relative to `root`."""
    files: dict[str, str] = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        if any(part in IGNORED_DIRS for part in relative.parts) or not path.is_file():
            continue
        files[relative.as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    return files


def changed_files(before: dict[str, str], after: dict[str, str]) -> list[str]:
    """`A path`, `M path`, or `D path` for each file added, changed, or removed."""
    changes = []
    for path in sorted(set(before) | set(after)):
        if path not in before:
            changes.append(f"A {path}")
        elif path not in after:
            changes.append(f"D {path}")
        elif before[path] != after[path]:
            changes.append(f"M {path}")
    return changes


def verdict_of(parts: list[PartResult]) -> str:
    passed = sum(1 for part in parts if part.passed)
    if parts and passed == len(parts):
        return PASS
    return PARTIAL if passed else FAIL


def judge(scenario: dict, project: Path, answer: str, before: dict[str, str]) -> Judgement:
    """Judge `project` and `answer` against the scenario's parts."""
    changes = changed_files(before, snapshot(project))
    builder = _Builder(project, scenario.get("binary"))
    parts = []
    for part in scenario["parts"]:
        result = PartResult(part["name"])
        for check in part["checks"]:
            result.checks.append(_check(check, answer, changes, builder))
        parts.append(result)
    return Judgement(verdict_of(parts), parts, changes)


def _check(check: dict, answer: str, changes: list[str], builder: "_Builder") -> CheckResult:
    if "answer" in check:
        missing = [
            "|".join(group)
            for group in check["answer"]
            if not any(re.search(alternative, answer, re.IGNORECASE) for alternative in group)
        ]
        detail = "missing: " + "; ".join(missing) if missing else "every group named"
        return CheckResult("answer", not missing, detail)
    if "unchanged" in check:
        return CheckResult("unchanged", not changes, ", ".join(changes) if changes else "no file changed")
    if "run" in check:
        return builder.run(check)
    raise ValueError(f"unknown check: {sorted(check)}")


class _Builder:
    """Builds the project once, on the first `run` check, and runs its binary."""

    def __init__(self, project: Path, binary: str | None) -> None:
        self.project = project
        self.binary = binary
        self.built: bool | None = None
        self.build_error = ""

    def run(self, check: dict) -> CheckResult:
        label = "run " + " ".join(check["run"])
        if not self.binary:
            return CheckResult(label, False, "the scenario names no binary")
        if self.built is None:
            self._build()
        if not self.built:
            return CheckResult(label, False, f"does not build: {self.build_error}")
        executable = self.project / "target" / "debug" / self.binary
        try:
            done = subprocess.run(
                [str(executable), *check["run"]],
                cwd=self.project,
                capture_output=True,
                text=True,
                timeout=RUN_LIMIT_S,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            return CheckResult(label, False, f"did not run: {error}")
        out = done.stdout.strip()
        expected_exit = check.get("exit", 0)
        if "stdout_re" in check:
            matched = re.fullmatch(check["stdout_re"], out) is not None
        else:
            matched = out == check["stdout"]
        passed = matched and done.returncode == expected_exit
        detail = f"exit {done.returncode}, printed {out!r}"
        if done.stderr.strip():
            detail += f", stderr {done.stderr.strip()[:200]!r}"
        return CheckResult(label, passed, detail)

    def _build(self) -> None:
        try:
            done = subprocess.run(
                ["cargo", "build", "--quiet"],
                cwd=self.project,
                capture_output=True,
                text=True,
                timeout=BUILD_LIMIT_S,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            self.built, self.build_error = False, str(error)
            return
        self.built = done.returncode == 0
        lines = [line for line in done.stderr.splitlines() if line.startswith("error")]
        self.build_error = "; ".join(lines[:3]) or done.stderr.strip()[-300:]
