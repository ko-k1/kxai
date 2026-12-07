"""Tests for scripts/parity/: the runner's own parts, with a stand-in harness and no model.

The scenarios' hidden checks are proven by `run.py --self-test` (each fixture
FAIL, each reference PASS); these tests prove what the runner does around
them: scratch homes, verdicts never assumed, time limits, and the table.
"""

from __future__ import annotations

import os
import sys
import tempfile
import time
import unittest
from pathlib import Path

from support import ROOT

sys.path.insert(0, str(ROOT / "scripts" / "parity"))

import harnesses  # noqa: E402
import judge  # noqa: E402
import run  # noqa: E402

MODEL = harnesses.Model("http://127.0.0.1:9/v1", "stand-in-model", 4096)
QUESTION = {
    "id": "T1",
    "title": "A question",
    "project": "shapes",
    "turns": ["How is a rectangle's area computed?"],
    "parts": [{"name": "answers", "checks": [{"answer": [["area\\.rs"]]}, {"unchanged": True}]}],
}


class StandIn(harnesses.Harness):
    """A harness that runs a Python snippet with the prompt as its argument."""

    name = "stand-in"

    def __init__(self, script: str, setup_error: str = "", setup_s: float = 0.0) -> None:
        self.script = script
        self.setup_error = setup_error
        self.setup_s = setup_s

    def setup(self, ctx: harnesses.RunContext) -> None:
        time.sleep(self.setup_s)
        if self.setup_error:
            raise harnesses.SetupError(self.setup_error)

    def command(self, ctx: harnesses.RunContext, prompt: str, turn: int) -> list[str]:
        return [sys.executable, "-c", self.script, prompt]


class ParityTest(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def run_stand_in(self, harness: harnesses.Harness, scenario: dict = QUESTION, limit_s: int = 60) -> dict:
        return run.run_one(harness, run.SCENARIOS, scenario, self.base / "run", MODEL, limit_s)

    def test_the_scratch_environment_points_every_home_at_the_scratch_home(self) -> None:
        home = self.base / "home"
        base = {
            "HOME": "/home/someone",
            "PATH": "/usr/bin",
            "XDG_CONFIG_HOME": "/home/someone/.config",
            "OPENAI_API_KEY": "secret",
            "KILO_API_KEY": "secret",
        }
        env = run.scratch_env(home, base)
        for key in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"):
            self.assertTrue(Path(env[key]).is_relative_to(home), f"{key}={env[key]}")
        self.assertEqual(env["RUSTUP_HOME"], "/home/someone/.rustup")
        self.assertEqual(env["CARGO_HOME"], "/home/someone/.cargo")
        self.assertEqual(env["PATH"], "/usr/bin")
        self.assertNotIn("OPENAI_API_KEY", env)
        self.assertNotIn("KILO_API_KEY", env)

    def test_a_right_answer_with_nothing_changed_passes(self) -> None:
        result = self.run_stand_in(StandIn("import sys; print('see src/area.rs')"))
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertEqual(result["answer"], "see src/area.rs")
        self.assertEqual(result["exits"], [0])
        self.assertEqual(result["files_changed"], [])

    def test_a_runs_time_counts_its_turns_not_its_setup(self) -> None:
        result = self.run_stand_in(StandIn("print('see src/area.rs')", setup_s=2.0))
        self.assertGreaterEqual(result["setup_seconds"], 2.0)
        self.assertLess(result["seconds"], 2.0)

    def test_a_changed_file_fails_a_question_and_is_listed(self) -> None:
        script = "open('src/area.rs', 'a').write('// x\\n'); print('see src/area.rs')"
        result = self.run_stand_in(StandIn(script))
        self.assertEqual(result["verdict"], judge.FAIL)
        self.assertEqual(result["files_changed"], ["M src/area.rs"])

    def test_a_harness_that_does_not_start_reads_fail_with_the_reason(self) -> None:
        class Absent(StandIn):
            def command(self, ctx, prompt, turn):
                return [str(self_base / "no-such-harness")]

        self_base = self.base
        result = self.run_stand_in(Absent(""))
        self.assertEqual(result["verdict"], judge.FAIL)
        self.assertTrue(result["reason"].startswith("no result: did not start"), result["reason"])

    def test_a_harness_that_cannot_be_set_up_reads_fail_with_the_reason(self) -> None:
        result = self.run_stand_in(StandIn("print('see src/area.rs')", setup_error="no daemon"))
        self.assertEqual(result["verdict"], judge.FAIL)
        self.assertEqual(result["reason"], "no result: no daemon")

    def test_a_judge_that_fails_reads_fail_never_pass(self) -> None:
        broken = {**QUESTION, "parts": [{"name": "broken", "checks": [{"no_such_check": True}]}]}
        result = self.run_stand_in(StandIn("print('see src/area.rs')"), scenario=broken)
        self.assertEqual(result["verdict"], judge.FAIL)
        self.assertIn("the judge failed", result["reason"])

    def test_a_run_past_its_limit_is_stopped_with_what_it_started(self) -> None:
        pid_file = self.base / "child.pid"
        script = (
            "import subprocess, sys, time; "
            f"child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)']); "
            f"open({str(pid_file)!r}, 'w').write(str(child.pid)); time.sleep(120)"
        )
        started = time.monotonic()
        result = self.run_stand_in(StandIn(script), limit_s=2)
        self.assertLess(time.monotonic() - started, 30)
        self.assertEqual(result["verdict"], judge.FAIL)
        self.assertTrue(result["reason"].startswith("timeout after 2 s"), result["reason"])
        child = int(pid_file.read_text())
        for _ in range(50):
            try:
                os.kill(child, 0)
            except ProcessLookupError:
                break
            time.sleep(0.1)
        else:
            self.fail(f"the harness's child {child} was left running")

    def test_the_verdict_is_pass_only_when_every_part_passes(self) -> None:
        passing = judge.PartResult("a", [judge.CheckResult("x", True)])
        failing = judge.PartResult("b", [judge.CheckResult("x", True), judge.CheckResult("y", False)])
        self.assertEqual(judge.verdict_of([passing, passing]), judge.PASS)
        self.assertEqual(judge.verdict_of([passing, failing]), judge.PARTIAL)
        self.assertEqual(judge.verdict_of([failing]), judge.FAIL)
        self.assertEqual(judge.verdict_of([]), judge.FAIL)

    def test_the_table_puts_each_run_under_its_harness_with_its_note(self) -> None:
        results = [
            {"scenario": "P1", "title": "A question", "harness": "koteli", "verdict": "PASS", "seconds": 3.2,
             "tokens": None, "exits": [0], "files_changed": [], "reason": "", "parts": []},
            {"scenario": "P1", "title": "A question", "harness": "opencode", "verdict": "FAIL", "seconds": 61.0,
             "tokens": 12345, "exits": [None], "files_changed": ["M src/a.rs"], "reason": "timeout after 60 s",
             "parts": []},
        ]
        lines = run.table(results).splitlines()
        self.assertEqual(lines[0], "| Scenario | koteli | opencode |")
        self.assertEqual(lines[2], "| P1 A question | PASS · 3 s | FAIL · 61 s · 12,345 tok |")
        self.assertIn("| P1 on opencode | FAIL | 61 s | 12,345 | — | M src/a.rs | timeout after 60 s |", lines)

    def test_a_fixture_name_loses_its_suffix_when_copied(self) -> None:
        dest = self.base / "copy"
        run.copy_tree(run.PROJECTS / "shapes", dest)
        self.assertTrue((dest / "Cargo.toml").is_file())
        self.assertFalse((dest / "Cargo.toml.fixture").exists())

    def test_koteli_calls_its_cli_only_once_its_scratch_daemon_records_its_endpoint(self) -> None:
        # Until then the CLI falls back to the default port, where the user's
        # own daemon may listen: stand-in binaries log each CLI call and
        # whether the scratch daemon's endpoint record existed at the time.
        bin_dir = self.base / "bin"
        bin_dir.mkdir()
        (bin_dir / "kotelid").write_text(
            f"#!{sys.executable}\n"
            "import json, os, sys, time\n"
            "port = int(sys.argv[sys.argv.index('--port') + 1])\n"
            "time.sleep(1.5)\n"
            "path = os.path.join(os.environ['HOME'], '.koteli', 'daemon.json')\n"
            "os.makedirs(os.path.dirname(path), exist_ok=True)\n"
            "open(path, 'w').write(json.dumps({'port': port, 'pid': os.getpid()}))\n"
            "time.sleep(60)\n"
        )
        (bin_dir / "koteli-cli").write_text(
            f"#!{sys.executable}\n"
            "import os, sys\n"
            "home = os.environ['HOME']\n"
            "seen = os.path.exists(os.path.join(home, '.koteli', 'daemon.json'))\n"
            "open(os.path.join(home, 'cli-calls.log'), 'a').write(f'{sys.argv[1]} {seen}\\n')\n"
        )
        for name in ("kotelid", "koteli-cli"):
            (bin_dir / name).chmod(0o755)
        koteli = harnesses.Koteli(bin_dir)
        home = self.base / "home"
        run.make_home(home)
        project = self.base / "project"
        project.mkdir()
        ctx = harnesses.RunContext(project, home, self.base, run.scratch_env(home), MODEL, 60)
        try:
            koteli.setup(ctx)
        finally:
            koteli.teardown(ctx)
        calls = (home / "cli-calls.log").read_text().split()
        self.assertEqual(calls[-2:], ["login", "True"])
        self.assertNotIn("False", calls, calls)

    def test_the_adapters_read_the_final_answer(self) -> None:
        koteli = harnesses.Koteli(self.base)
        self.assertEqual(koteli.answer('{"reply": "done", "status": "completed"}'), "done")
        opencode = harnesses.Opencode()
        events = "\n".join(
            [
                '{"type": "text", "part": {"type": "text", "text": "first"}}',
                '{"type": "step_finish", "part": {"tokens": {"input": 100, "output": 20}}}',
                '{"type": "text", "part": {"type": "text", "text": "final"}}',
                '{"type": "step_finish", "part": {"tokens": {"input": 150, "output": 30}}}',
            ]
        )
        self.assertEqual(opencode.answer(events), "final")
        self.assertEqual(opencode.tokens(events), 300)


if __name__ == "__main__":
    unittest.main()
