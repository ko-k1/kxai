"""Run koteli's full gate: three lanes at once, each stopping at its first failing step.

It runs nothing while the disk cargo builds on is too full for a build.
scripts/check_agent_files.py fails when this step list, the full gate in
.agents/reference/commands.md, and the CI workflow disagree.
"""

from __future__ import annotations

import argparse
import io
import os
import shlex
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import NamedTuple


ROOT = Path(__file__).resolve().parents[4]
LOOP_SCRIPT = ROOT / ".agents" / "skills" / "improve-agents" / "scripts" / "loop.py"
CI_WORKFLOW = ROOT / ".github" / "workflows" / "rust.yml"

GIB = 2**30
# WHY: a build of the whole workspace takes about 20 GB. A disk that fills
# midway fails a step in a way that reads like a compile error.
BUILD_GIB = 20
# The same build without debug info or incremental state, and what it needs.
SMALL_BUILD = {
    "CARGO_INCREMENTAL": "0",
    "CARGO_PROFILE_DEV_DEBUG": "0",
    "CARGO_PROFILE_TEST_DEBUG": "0",
}
SMALL_BUILD_GIB = 5


def ci_env(workflow: Path = CI_WORKFLOW) -> dict[str, str]:
    """The variables the CI workflow's top-level `env:` block sets for every job.

    WHY: the gate runs its steps with them, so a step sees what it sees in CI.
    A test that reads cargo's output passed this gate and failed only in CI,
    where CARGO_TERM_COLOR=always colors that output.
    """
    try:
        text = workflow.read_text(encoding="utf-8")
    except FileNotFoundError:
        return {}
    env: dict[str, str] = {}
    in_block = False
    for line in text.splitlines():
        if line.rstrip() == "env:":
            in_block = True
            continue
        if not in_block or not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line[0].isspace():
            break
        name, separator, value = line.strip().partition(":")
        if separator:
            env[name.strip()] = value.split(" #", 1)[0].strip().strip("\"'")
    return env


def gate_lanes(exclude_gui: bool) -> list[list[list[str]]]:
    """The gate's steps in lanes that need nothing from each other.

    WHY lanes: the script tests take about two minutes and wait for nothing
    cargo builds, and the quick checks answer in seconds instead of last.
    """
    exclude = ["--exclude", "koteli-gui"] if exclude_gui else []
    return [
        [
            ["cargo", "fmt", "--all", "--", "--check"],
            ["cargo", "check", "--workspace", "--all-targets", *exclude],
            # WHY: the TUI benchmark library compiles only with this feature,
            # so the workspace check above never builds it.
            ["cargo", "check", "-p", "koteli", "--features", "phase0-bench", "--benches"],
            ["cargo", "clippy", "--workspace", "--all-targets", *exclude, "--", "-D", "warnings"],
            ["cargo", "test", "--workspace", "--all-targets", *exclude],
            # WHY: `--all-targets` skips doctests; only `--doc` runs them.
            ["cargo", "test", "--workspace", "--doc", *exclude],
        ],
        [
            ["python", "scripts/check_dependency_boundaries.py"],
            ["python", "scripts/generate_dependency_graph.py", "--check"],
            ["python", "scripts/check_markdown_links.py"],
            ["python", "scripts/check_docs.py"],
            ["python", "scripts/check_agent_files.py"],
        ],
        [
            ["python", "-B", "-m", "unittest", "discover", "-s", "scripts/tests"],
        ],
    ]


def gate_steps(exclude_gui: bool) -> list[list[str]]:
    return [step for lane in gate_lanes(exclude_gui) for step in lane]


def low_disk(environment: dict[str, str]) -> str | None:
    """Why a build would fill the disk and what to do instead, or None if there is room."""
    small = all(environment.get(name) == value for name, value in SMALL_BUILD.items())
    needed = SMALL_BUILD_GIB if small else BUILD_GIB
    target = (ROOT / environment.get("CARGO_TARGET_DIR", "target")).resolve()
    # The directory may not be there before the first build.
    place = next(path for path in (target, *target.parents) if path.exists())
    free = shutil.disk_usage(place).free / GIB
    if free >= needed:
        return None
    advice = "" if small else (
        ", or run the gate with "
        + " ".join(f"{name}={value}" for name, value in SMALL_BUILD.items())
        + f", which needs about {SMALL_BUILD_GIB} GB"
    )
    return (
        f"gate: {free:.1f} GB free where cargo builds ({place}), and the gate needs about {needed} GB: "
        f"nothing was run. Free some first (`cargo clean`, once no other session builds there){advice}."
    )


def executable(step: list[str]) -> list[str]:
    # WHY: run the Python checks with the interpreter running this gate, so a
    # missing or different `python` on PATH cannot change the result.
    if step[0] == "python":
        return [sys.executable, *step[1:]]
    return step


class Failure(NamedTuple):
    index: int
    exit: int
    command: str


def run_lanes(lanes: list[list[list[str]]], environment: dict[str, str]) -> list[Failure]:
    """Run the lanes at once, each up to its first failing step; the failures, in step order."""
    total = sum(len(lane) for lane in lanes)
    printing = threading.Lock()
    # WHY: a pipe on Windows takes the system's code page, where a mark the
    # checks print would fail the step that prints it.
    captured = {**environment, "PYTHONIOENCODING": "utf-8"}

    def say(text: str) -> None:
        with printing:
            print(text, flush=True)

    def run_lane(first: int, lane: list[list[str]], live: bool) -> Failure | None:
        for index, step in enumerate(lane, start=first):
            command = shlex.join(step)
            title = f"[{index}/{total}]"
            if live:
                say(f"==> {title} {command}")
            started = time.monotonic()
            try:
                result = subprocess.run(
                    executable(step),
                    cwd=ROOT,
                    env=environment if live else captured,
                    check=False,
                    stdin=subprocess.DEVNULL,
                    stdout=None if live else subprocess.PIPE,
                    stderr=None if live else subprocess.STDOUT,
                )
                exit_code, output = result.returncode, result.stdout or b""
            except FileNotFoundError:
                exit_code, output = 1, f"gate: {step[0]} is not on PATH\n".encode()
            text = output.decode("utf-8", "replace")
            if text and not text.endswith("\n"):
                text += "\n"
            say(f"{text}<== {title} exit {exit_code} in {time.monotonic() - started:.1f} s: {command}")
            if exit_code != 0:
                return Failure(index, exit_code, command)
        return None

    # WHY only the first lane prints as it runs: its cargo steps are the long
    # ones, and a hang has to show where it stopped. The others print each
    # step whole, so no line lands inside another's.
    with ThreadPoolExecutor(max_workers=len(lanes)) as pool:
        futures = []
        first = 1
        for number, lane in enumerate(lanes):
            futures.append(pool.submit(run_lane, first, lane, number == 0))
            first += len(lane)
        return [failure for future in futures if (failure := future.result()) is not None]


def main() -> int:
    for stream in (sys.stdout, sys.stderr):
        # WHY: a console may lack a character a step printed.
        if isinstance(stream, io.TextIOWrapper):
            stream.reconfigure(errors="backslashreplace")
    parser = argparse.ArgumentParser(description="Run koteli's full gate.")
    parser.add_argument(
        "--exclude-gui",
        action="store_true",
        help="skip koteli-gui, as the Linux CI job does",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="print the steps without running them",
    )
    args = parser.parse_args()

    lanes = gate_lanes(args.exclude_gui)
    if args.list:
        print("\n".join(shlex.join(step) for lane in lanes for step in lane))
        return 0

    ci = ci_env()
    if ci:
        print("gate: with CI's variables " + " ".join(f"{name}={value}" for name, value in ci.items()), flush=True)
    environment = {**os.environ, **ci}
    problem = low_disk(environment)
    if problem is not None:
        print(problem, file=sys.stderr)
        return 1
    started = time.monotonic()
    failures = run_lanes(lanes, environment)
    for failure in failures:
        print(
            f"gate failed at step {failure.index} (exit {failure.exit}): {failure.command}",
            file=sys.stderr,
        )
    if failures:
        return failures[0].exit

    print(f"gate passed: {sum(len(lane) for lane in lanes)} steps in {time.monotonic() - started:.0f} s", flush=True)
    # WHY: a passing gate is where every task ends, so it is the one place a
    # tool-neutral reminder reliably reaches the agent — Hermes nudges in code
    # rather than trusting the prompt alone.
    nudge = subprocess.run([sys.executable, str(LOOP_SCRIPT), "nudge"], cwd=ROOT, check=False)
    if nudge.returncode != 0:
        print("gate: the loop nudge failed; run loop.py status to see why", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
