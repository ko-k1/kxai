"""Run koteli's full gate in order and stop at the first failing step.

scripts/check_agent_files.py fails when this step list, the full gate in
.agents/reference/commands.md, and the CI workflow disagree.
"""

from __future__ import annotations

import argparse
import shlex
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[4]
LOOP_SCRIPT = ROOT / ".agents" / "skills" / "improve-agents" / "scripts" / "loop.py"


def gate_steps(exclude_gui: bool) -> list[list[str]]:
    exclude = ["--exclude", "koteli-gui"] if exclude_gui else []
    return [
        ["cargo", "fmt", "--all", "--", "--check"],
        ["cargo", "check", "--workspace", "--all-targets", *exclude],
        # WHY: the TUI benchmark library compiles only with this feature, so
        # the workspace check above never builds it.
        ["cargo", "check", "-p", "koteli", "--features", "phase0-bench", "--benches"],
        ["cargo", "clippy", "--workspace", "--all-targets", *exclude, "--", "-D", "warnings"],
        ["cargo", "test", "--workspace", "--all-targets", *exclude],
        # WHY: `--all-targets` skips doctests; only `--doc` runs them.
        ["cargo", "test", "--workspace", "--doc", *exclude],
        ["python", "scripts/check_dependency_boundaries.py"],
        ["python", "scripts/generate_dependency_graph.py", "--check"],
        ["python", "scripts/check_markdown_links.py"],
        ["python", "scripts/check_docs.py"],
        ["python", "scripts/check_agent_files.py"],
        ["python", "-B", "-m", "unittest", "discover", "-s", "scripts/tests"],
    ]


def executable(step: list[str]) -> list[str]:
    # WHY: run the Python checks with the interpreter running this gate, so a
    # missing or different `python` on PATH cannot change the result.
    if step[0] == "python":
        return [sys.executable, *step[1:]]
    return step


def main() -> int:
    parser = argparse.ArgumentParser(description="Run koteli's full gate in order.")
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

    steps = gate_steps(args.exclude_gui)
    if args.list:
        print("\n".join(shlex.join(step) for step in steps))
        return 0

    for index, step in enumerate(steps, start=1):
        command = shlex.join(step)
        print(f"==> [{index}/{len(steps)}] {command}", flush=True)
        try:
            result = subprocess.run(executable(step), cwd=ROOT, check=False)
        except FileNotFoundError:
            print(f"gate: {step[0]} is not on PATH", file=sys.stderr)
            return 1
        if result.returncode != 0:
            print(
                f"gate failed at step {index} (exit {result.returncode}): {command}",
                file=sys.stderr,
            )
            return result.returncode

    print(f"gate passed: {len(steps)} steps", flush=True)
    # WHY: a passing gate is where every task ends, so it is the one place a
    # tool-neutral reminder reliably reaches the agent — Hermes nudges in code
    # rather than trusting the prompt alone.
    nudge = subprocess.run([sys.executable, str(LOOP_SCRIPT), "nudge"], cwd=ROOT, check=False)
    if nudge.returncode != 0:
        print("gate: the loop nudge failed; run loop.py status to see why", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
