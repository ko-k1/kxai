"""Tests for the full gate: its environment, lanes, and disk check, .agents/skills/verify-change/scripts/gate.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
GATE = ROOT / ".agents" / "skills" / "verify-change" / "scripts" / "gate.py"

WORKFLOW = """name: Rust

on:
  push:
    branches: [ "dev" ]

env:
  CARGO_TERM_COLOR: always
  # a comment line
  RUST_BACKTRACE: "1"  # trailing comment

jobs:
  build:
    env:
      JOB_ONLY: yes
    steps:
    - run: cargo test
"""


def load_gate():
    spec = importlib.util.spec_from_file_location("koteli_gate_under_test", GATE)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class CiEnvTest(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.dir = Path(scratch.name)
        self.gate = load_gate()

    def test_reads_the_variables_every_job_gets(self) -> None:
        workflow = self.dir / "rust.yml"
        workflow.write_text(WORKFLOW, encoding="utf-8")
        self.assertEqual(
            self.gate.ci_env(workflow),
            {"CARGO_TERM_COLOR": "always", "RUST_BACKTRACE": "1"},
        )

    def test_a_missing_workflow_sets_nothing(self) -> None:
        self.assertEqual(self.gate.ci_env(self.dir / "absent.yml"), {})


def step(code: str) -> list[str]:
    return ["python", "-c", code]


class LanesTest(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.dir = Path(scratch.name)
        self.gate = load_gate()

    def run_lanes(self, *lanes: list[list[str]]) -> tuple[list[int], str]:
        """The indexes of the failed steps, and what the gate printed."""
        with contextlib.redirect_stdout(io.StringIO()) as output:
            failures = self.gate.run_lanes(list(lanes), dict(self.gate.os.environ))
        return [failure.index for failure in failures], output.getvalue()

    def touch(self, name: str) -> list[str]:
        return step(f"open({str(self.dir / name)!r}, 'w').close()")

    def test_the_lanes_hold_every_step_once(self) -> None:
        lanes = self.gate.gate_lanes(False)
        self.assertEqual([step for lane in lanes for step in lane], self.gate.gate_steps(False))
        self.assertEqual({lane[0][0] for lane in lanes[:1]}, {"cargo"})
        self.assertTrue(all(step[0] == "cargo" for step in lanes[0]))
        self.assertTrue(all(step[0] == "python" for lane in lanes[1:] for step in lane))

    def test_a_failure_ends_its_lane_and_no_other(self) -> None:
        failed, output = self.run_lanes(
            [self.touch("a1"), self.touch("a2")],
            [step("print('why it ' + 'failed'); raise SystemExit(3)"), self.touch("b2")],
            [self.touch("c1")],
        )
        self.assertEqual(failed, [3])
        self.assertEqual(sorted(path.name for path in self.dir.iterdir()), ["a1", "a2", "c1"])
        self.assertIn("why it failed", output)
        self.assertRegex(output, r"\[3/5\] exit 3 in \d+\.\d s: python -c")
        self.assertRegex(output, r"\[2/5\] exit 0 in \d+\.\d s: python -c")

    def test_the_lanes_run_at_once(self) -> None:
        # Each step waits for the file the other lane's step writes, so one
        # lane after the other would time out.
        def meet(mine: str, other: str) -> list[str]:
            return step(
                "import pathlib, sys, time\n"
                f"d = pathlib.Path({str(self.dir)!r}); (d / {mine!r}).touch(); end = time.monotonic() + 20\n"
                f"while not (d / {other!r}).exists():\n"
                "    if time.monotonic() > end: sys.exit(1)\n"
                "    time.sleep(0.01)\n"
            )

        self.assertEqual(self.run_lanes([meet("a", "b")], [meet("b", "a")])[0], [])

    def test_a_steps_output_is_utf_8_whatever_the_system_uses(self) -> None:
        # A pipe on Windows has the system's code page, where a mark the
        # checks print is an error of its own.
        with mock.patch.dict(self.gate.os.environ, {"PYTHONIOENCODING": "ascii"}):
            failed, output = self.run_lanes([], [step("print(chr(0x1F7E1) + ' Partial')")])
        self.assertEqual(failed, [])
        self.assertIn("\U0001f7e1 Partial", output)

    def test_a_program_that_is_missing_fails_its_step(self) -> None:
        failed, output = self.run_lanes([["koteli-no-such-program"]], [self.touch("b1")])
        self.assertEqual(failed, [1])
        self.assertIn("koteli-no-such-program is not on PATH", output)
        self.assertTrue((self.dir / "b1").exists())


class ConsoleTest(unittest.TestCase):
    def test_the_gate_prints_on_a_console_that_lacks_a_character(self) -> None:
        gate = load_gate()
        raw = io.BytesIO()

        def run_lanes(lanes, environment):
            print("\U0001f7e1 Partial")
            return [gate.Failure(1, 7, "a step")]

        with (
            mock.patch.object(gate, "low_disk", return_value=None),
            mock.patch.object(gate, "run_lanes", run_lanes),
            mock.patch.object(sys, "argv", ["gate.py"]),
            mock.patch.object(sys, "stdout", io.TextIOWrapper(raw, encoding="ascii")),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            self.assertEqual(gate.main(), 7)
            sys.stdout.flush()
            self.assertIn(b"\\U0001f7e1 Partial", raw.getvalue())


class DiskTest(unittest.TestCase):
    def setUp(self) -> None:
        self.gate = load_gate()

    def low_disk(self, free_gib: float, **environment: str) -> str | None:
        with mock.patch.object(self.gate.shutil, "disk_usage", return_value=mock.Mock(free=int(free_gib * 2**30))):
            return self.gate.low_disk(environment)

    def test_a_low_disk_is_named_with_the_way_out(self) -> None:
        self.assertIsNone(self.low_disk(20.5))
        message = self.low_disk(19.5)
        self.assertIn("19.5 GB free", message)
        self.assertIn("cargo clean", message)
        self.assertIn("CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0", message)

    def test_a_small_build_needs_less(self) -> None:
        self.assertIsNone(self.low_disk(10, **self.gate.SMALL_BUILD))
        self.assertIn("1.0 GB free", self.low_disk(1, **self.gate.SMALL_BUILD))
        partly = {**self.gate.SMALL_BUILD, "CARGO_INCREMENTAL": "1"}
        self.assertIn("10.0 GB free", self.low_disk(10, **partly))

    def test_the_disk_that_is_measured_is_the_target_directorys(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            missing = Path(scratch) / "not" / "built" / "yet"
            with mock.patch.object(self.gate.shutil, "disk_usage", return_value=mock.Mock(free=0)) as usage:
                self.gate.low_disk({"CARGO_TARGET_DIR": str(missing)})
            usage.assert_called_once_with(Path(scratch).resolve())

    def test_the_gate_runs_nothing_on_a_low_disk(self) -> None:
        with (
            mock.patch.object(self.gate.shutil, "disk_usage", return_value=mock.Mock(free=0)),
            mock.patch.object(self.gate, "run_lanes") as run,
            mock.patch.object(sys, "argv", ["gate.py"]),
            contextlib.redirect_stderr(io.StringIO()) as errors,
        ):
            self.assertEqual(self.gate.main(), 1)
        run.assert_not_called()
        self.assertIn("0.0 GB free", errors.getvalue())


if __name__ == "__main__":
    unittest.main()
