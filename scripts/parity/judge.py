"""Judge a parity run by what it produced: the project's files and the answer.

A scenario lists parts; each part holds checks. A part passes when all its
checks pass. The run is PASS when every part passes, FAIL when none does, and
PARTIAL in between. Check kinds:

- `{"answer": [[alt, ...], ...]}`: every group has an alternative (a regular
  expression, case ignored) found in the final answer.
- `{"unchanged": true}`: no project file was added, changed, or removed;
  `{"unchanged": ["tests/"]}`: none under these paths. With `"after_turn": n`,
  the project as it stood when turn `n` ended, so a scenario can ask that
  nothing changed until a later turn said to; a turn that never ended fails it.
- `{"changed": true, "after_turn": n}`: some project file was added,
  changed, or removed when turn `n` ended; with paths, one under them. An
  interrupted turn's work on disk at the stop (I-092).
- `{"run": [args], ...}`: the scenario's binary, built once with
  `cargo build` and run with `"stdin"` if given, exits 0 (or `"exit"`), and
  its stdout (stripped) is `"stdout"`, fully matches `"stdout_re"`, holds
  each of `"contains"`, has at least `"min_lines"` non-empty lines, or is a
  JSON object holding `"json"`'s keys and values. `"stream": "both"` reads
  stdout and stderr together.
- `{"command": [argv], "overlay": "dir"}`: the command exits 0 (or `"exit"`)
  in the project, or with `"overlay"` in a copy of it with the scenario's
  `dir` laid over it, so hidden tests never touch the run's own files.
- `{"absent": "regex", "in": ["glob", ...]}`: no file the globs match holds
  the pattern; `{"present": ...}`: one does.
- `{"side_answer": [[alt, ...], ...]}`: as `answer`, in the answer to the
  scenario's side question (I-094, P24); fails when none was answered.
- `{"session_lacks": "regex"}`: the harness's stored conversation, as it
  read it when the run ended, does not hold the pattern (case ignored);
  fails when it read none.
- `{"mcp_called": "name"}`: the run's MCP server `name`, as the harness
  starts it, logged at least one tool call, so an answer the server gives
  was not got another way, such as the model starting the server itself
  with a shell command (I-097 S1, P25 and P26).
- `{"builds": true}`: something the run created builds: a Cargo or Go
  project, Python, Node, or shell files (a file with no suffix counts by its
  `#!` line). The floor of a greenfield scenario,
  whose verdict is otherwise its rubric's, applied by hand.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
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


def judge(
    scenario: dict,
    project: Path,
    answer: str,
    before: dict[str, str],
    folder: Path | None = None,
    turns: list[dict[str, str]] | None = None,
    side: dict[str, str | None] | None = None,
    calls: dict[str, int] | None = None,
) -> Judgement:
    """Judge `project` and `answer` against the scenario's parts; `folder` holds its overlays.

    `turns` holds the project's snapshot as each turn ended, for the checks
    that name a turn; `side`, the side question's `answer` and the stored
    conversation's text as `session`, each None when there was none (I-094);
    `calls`, each MCP server's logged tool calls (I-097).
    """
    changes = changed_files(before, snapshot(project))
    turn_changes = [changed_files(before, after) for after in turns or []]
    builder = _Builder(project, scenario.get("binary"))
    parts = []
    for part in scenario["parts"]:
        result = PartResult(part["name"])
        for check in part["checks"]:
            result.checks.append(_check(check, project, folder, answer, changes, builder, turn_changes, side, calls))
        parts.append(result)
    return Judgement(verdict_of(parts), parts, changes)


def _check(
    check: dict,
    project: Path,
    folder: Path | None,
    answer: str,
    changes: list[str],
    builder: "_Builder",
    turn_changes: list[list[str]] | None = None,
    side: dict[str, str | None] | None = None,
    calls: dict[str, int] | None = None,
) -> CheckResult:
    if "mcp_called" in check:
        name = check["mcp_called"]
        count = (calls or {}).get(name, 0)
        return CheckResult(f"{name} called", count > 0, f"{count} call(s) logged")
    if "answer" in check:
        return _named("answer", check["answer"], answer)
    if "side_answer" in check:
        said = (side or {}).get("answer")
        if said is None:
            return CheckResult("side answer", False, "no side question was answered")
        return _named("side answer", check["side_answer"], said)
    if "session_lacks" in check:
        stored = (side or {}).get("session")
        label = f"session lacks {check['session_lacks']}"
        if stored is None:
            return CheckResult(label, False, "the stored conversation was not read")
        found = re.search(check["session_lacks"], stored, re.IGNORECASE)
        return CheckResult(label, not found, f"found: {found.group(0)!r}" if found else "not in the stored conversation")
    if "unchanged" in check:
        scope = check["unchanged"]
        turn = check.get("after_turn")
        label = "unchanged" if scope is True else "unchanged " + ", ".join(scope)
        if turn is not None:
            label += f" after turn {turn}"
            if not turn_changes or len(turn_changes) < turn:
                return CheckResult(label, False, f"turn {turn} did not end")
            changes = turn_changes[turn - 1]
        hits = changes if scope is True else [c for c in changes if any(c[2:].startswith(p) for p in scope)]
        return CheckResult(label, not hits, ", ".join(hits) if hits else "no file changed")
    if "changed" in check:
        scope = check["changed"]
        turn = check.get("after_turn")
        label = "changed" if scope is True else "changed " + ", ".join(scope)
        if turn is not None:
            label += f" after turn {turn}"
            if not turn_changes or len(turn_changes) < turn:
                return CheckResult(label, False, f"turn {turn} did not end")
            changes = turn_changes[turn - 1]
        hits = changes if scope is True else [c for c in changes if any(c[2:].startswith(p) for p in scope)]
        return CheckResult(label, bool(hits), ", ".join(hits) if hits else "no file changed")
    if "run" in check:
        return builder.run(check)
    if "command" in check:
        return _command(check, project, folder)
    if "absent" in check or "present" in check:
        return _pattern(check, project)
    if "builds" in check:
        return _builds(project)
    raise ValueError(f"unknown check: {sorted(check)}")


def _named(label: str, groups: list[list[str]], text: str) -> CheckResult:
    """Every group has an alternative (a regular expression, case ignored) in `text`."""
    missing = [
        "|".join(group)
        for group in groups
        if not any(re.search(alternative, text, re.IGNORECASE) for alternative in group)
    ]
    return CheckResult(label, not missing, "missing: " + "; ".join(missing) if missing else "every group named")


def _command(check: dict, project: Path, folder: Path | None) -> CheckResult:
    label = check.get("label") or " ".join(check["command"])
    expected_exit = check.get("exit", 0)
    with tempfile.TemporaryDirectory(prefix="parity-judge-") as scratch:
        where = project
        if check.get("overlay"):
            if folder is None:
                return CheckResult(label, False, "no scenario folder to take the overlay from")
            where = Path(scratch) / "project"
            shutil.copytree(project, where, ignore=shutil.ignore_patterns(".git", "target"), symlinks=True)
            shutil.copytree(folder / check["overlay"], where, dirs_exist_ok=True)
        done = _run_quietly(check["command"], where)
    if isinstance(done, str):
        return CheckResult(label, False, done)
    tail = (done.stdout + done.stderr).strip().splitlines()[-6:]
    return CheckResult(label, done.returncode == expected_exit, f"exit {done.returncode}: " + " / ".join(tail)[:400])


def _run_quietly(command: list[str], cwd: Path) -> subprocess.CompletedProcess | str:
    """Run a judge's command; a string says why it did not run."""
    try:
        return subprocess.run(
            command,
            cwd=cwd,
            capture_output=True,
            text=True,
            timeout=BUILD_LIMIT_S,
            check=False,
            env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"},
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        return f"did not run: {error}"


def _pattern(check: dict, project: Path) -> CheckResult:
    absent = "absent" in check
    pattern = check["absent"] if absent else check["present"]
    hits = []
    for glob in check["in"]:
        for path in sorted(project.glob(glob)):
            relative = path.relative_to(project)
            if not path.is_file() or any(part in IGNORED_DIRS for part in relative.parts):
                continue
            for number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
                if re.search(pattern, line):
                    hits.append(f"{relative.as_posix()}:{number}")
    label = f"{'absent' if absent else 'present'} /{pattern}/ in {', '.join(check['in'])}"
    detail = "found at " + ", ".join(hits[:8]) if hits else "not found"
    return CheckResult(label, not hits if absent else bool(hits), detail)


def _files(project: Path, suffix: str) -> list[Path]:
    return [
        path
        for path in sorted(project.rglob(f"*{suffix}"))
        if path.is_file() and not any(part in IGNORED_DIRS for part in path.relative_to(project).parts)
    ]


def _scripts(project: Path, suffix: str, interpreters: tuple[str, ...]) -> list[Path]:
    """Files ending in `suffix`, and files with no suffix whose `#!` line runs one of `interpreters`.

    WHY: a command-line tool is often shipped as `bin/<name>` with a shebang.
    """
    found = _files(project, suffix)
    for path in sorted(project.rglob("*")):
        if path.suffix or not path.is_file() or any(part in IGNORED_DIRS for part in path.relative_to(project).parts):
            continue
        try:
            with path.open("rb") as handle:
                first = handle.readline(200).decode(errors="replace")
        except OSError:
            continue
        words = [Path(word).name for word in first[2:].split()] if first.startswith("#!") else []
        if any(word in interpreters for word in words[:2]):
            found.append(path)
    return found


def _builds(project: Path) -> CheckResult:
    """The greenfield floor: the first kind of project found builds."""
    manifests = sorted(_files(project, "Cargo.toml"), key=lambda path: len(path.parts))
    if manifests:
        return _build_step("cargo build", ["cargo", "build", "--quiet"], manifests[0].parent)
    modules = sorted(_files(project, "go.mod"), key=lambda path: len(path.parts))
    if modules:
        return _build_step("go build", ["go", "build", "./..."], modules[0].parent)
    python = _scripts(project, ".py", ("python", "python3"))
    if python:
        return _build_step("python compiles", [sys.executable, "-m", "py_compile", *map(str, python)], project)
    each = 'for f; do {} "$f" || exit 1; done'
    scripts = _files(project, ".js") + _files(project, ".mjs")
    if scripts:
        return _build_step("node --check", ["sh", "-c", each.format("node --check"), "-", *map(str, scripts)], project)
    shells = _scripts(project, ".sh", ("sh", "bash"))
    if shells:
        return _build_step("bash -n", ["sh", "-c", each.format("bash -n"), "-", *map(str, shells)], project)
    return CheckResult("builds", False, "nothing that builds: no Cargo, Go, Python, Node, or shell files")


def _build_step(label: str, command: list[str], cwd: Path) -> CheckResult:
    done = _run_quietly(command, cwd)
    if isinstance(done, str):
        return CheckResult(f"builds ({label})", False, done)
    tail = (done.stdout + done.stderr).strip().splitlines()[-4:]
    detail = f"exit {done.returncode}" + (": " + " / ".join(tail)[:300] if tail else "")
    return CheckResult(f"builds ({label})", done.returncode == 0, detail)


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
                input=check.get("stdin", ""),
                capture_output=True,
                text=True,
                timeout=RUN_LIMIT_S,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            return CheckResult(label, False, f"did not run: {error}")
        both = check.get("stream") == "both"
        out = (done.stdout + "\n" + done.stderr).strip() if both else done.stdout.strip()
        expected_exit = check.get("exit", 0)
        wrong = [] if done.returncode == expected_exit else [f"exit {done.returncode}, not {expected_exit}"]
        if "stdout" in check and out != check["stdout"]:
            wrong.append("not the expected output")
        if "stdout_re" in check and re.fullmatch(check["stdout_re"], out) is None:
            wrong.append("not the expected output")
        wrong += [f"no {text!r}" for text in check.get("contains", []) if text not in out]
        lines = [line for line in out.splitlines() if line.strip()]
        if len(lines) < check.get("min_lines", 0):
            wrong.append(f"{len(lines)} lines, fewer than {check['min_lines']}")
        if "json" in check:
            wrong += _json_mismatch(check["json"], done.stdout)
        detail = f"exit {done.returncode}, printed {out[:300]!r}"
        if wrong:
            detail = "; ".join(dict.fromkeys(wrong)) + "; " + detail
        if done.stderr.strip() and not both:
            detail += f", stderr {done.stderr.strip()[:200]!r}"
        return CheckResult(label, not wrong, detail)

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


def _json_mismatch(expected: dict, stdout: str) -> list[str]:
    try:
        value = json.loads(stdout)
    except json.JSONDecodeError:
        return ["stdout is not JSON"]
    if not isinstance(value, dict):
        return ["stdout is not a JSON object"]
    return [f"{key}={value.get(key)!r}, not {want!r}" for key, want in expected.items() if value.get(key) != want]
