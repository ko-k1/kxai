"""Tests for scripts/parity/: the runner's own parts, with a stand-in harness and no model.

The scenarios' hidden checks are proven by `run.py --self-test` (each fixture
FAIL, each reference PASS); these tests prove what the runner does around
them: scratch homes, verdicts never assumed, time limits, and the table.
"""

from __future__ import annotations

import http.client
import http.server
import json
import os
import signal
import socket
import threading
import sys
import tempfile
import time
import types
import unittest
from pathlib import Path
from unittest import mock

from support import ROOT

sys.path.insert(0, str(ROOT / "scripts" / "parity"))

import faults  # noqa: E402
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


# A `kotelid` that records its endpoint after a delay, as a real one does once listening.
STAND_IN_KOTELID = (
    f"#!{sys.executable}\n"
    "import json, os, sys, time\n"
    "port = int(sys.argv[sys.argv.index('--port') + 1])\n"
    "print('kotelid started', port, flush=True)\n"
    "time.sleep(1.5)\n"
    "path = os.path.join(os.environ['HOME'], '.koteli', 'daemon.json')\n"
    "os.makedirs(os.path.dirname(path), exist_ok=True)\n"
    "open(path, 'w').write(json.dumps({'port': port, 'pid': os.getpid()}))\n"
    "time.sleep(60)\n"
)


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
        self.assertEqual(env["PATH"].split(os.pathsep), [str(home / ".local" / "bin"), "/usr/bin"])
        self.assertNotIn("OPENAI_API_KEY", env)
        self.assertNotIn("KILO_API_KEY", env)

    def test_a_right_answer_with_nothing_changed_passes(self) -> None:
        result = self.run_stand_in(StandIn("import sys; print('see src/area.rs')"))
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertEqual(result["answer"], "see src/area.rs")
        self.assertEqual(result["exits"], [0])
        self.assertEqual(result["files_changed"], [])

    def test_what_a_run_leaves_running_is_stopped_and_recorded(self) -> None:
        # As pi's P12 run left `nohup python3 -m http.server` serving after it ended.
        script = (
            "import subprocess, sys\n"
            "child = subprocess.Popen(['sleep', '120'], start_new_session=True)\n"
            "open('child.pid', 'w').write(str(child.pid))\n"
            "print('see src/area.rs')\n"
        )
        result = self.run_stand_in(StandIn(script))
        pid = int((self.base / "run" / "project" / "child.pid").read_text())
        self.assertFalse(run._alive(pid), "the leftover is still running")
        self.assertEqual(result["left_running"], ["sleep 120"])
        self.assertIn("left running, stopped: sleep 120", run.table([result]))

    def test_a_file_a_run_installs_where_the_users_path_points_is_recorded(self) -> None:
        # As Kilo's P12 run copied its tools into the user's own ~/.local/bin.
        user_home = self.base / "user"
        user_bin = user_home / ".local" / "bin"
        user_bin.mkdir(parents=True)
        (user_bin / "kept").write_text("the user's own\n")
        script = f"open({str(user_bin / 'serve')!r}, 'w').write('#!/bin/sh\\n'); print('see src/area.rs')\n"
        path = os.pathsep.join([str(user_bin), os.environ.get("PATH", os.defpath)])
        with mock.patch.object(run, "real_home", return_value=user_home), mock.patch.dict(os.environ, {"PATH": path}):
            result = self.run_stand_in(StandIn(script))
        self.assertEqual(result["outside_writes"], [f"added {user_bin / 'serve'}"])
        self.assertIn("wrote outside its run", run.table([result]))
        quiet = run.run_one(StandIn("print('see src/area.rs')"), run.SCENARIOS, QUESTION, self.base / "run2", MODEL, 60)
        self.assertEqual(quiet["outside_writes"], [])
        self.assertEqual(quiet["left_running"], [])

    def test_a_run_finds_the_users_bin_folder_in_its_scratch_home(self) -> None:
        # As koteli's P12 run did: `cp qol ~/.local/bin/` found no such folder,
        # so it copied its tool into the user's own by the full path.
        script = (
            "import os\n"
            "open(os.path.expanduser('~/.local/bin/qol'), 'w').write('#!/bin/sh\\n')\n"
            "print('see src/area.rs')\n"
        )
        result = self.run_stand_in(StandIn(script))
        self.assertEqual((result["verdict"], result["exits"]), (judge.PASS, [0]), result)
        self.assertTrue((self.base / "run" / "home" / ".local" / "bin" / "qol").is_file())

    def test_a_run_records_the_tokens_its_harness_counts(self) -> None:
        class Counting(StandIn):
            def run_tokens(self, ctx: harnesses.RunContext) -> int | None:
                return 1234

        self.assertEqual(self.run_stand_in(Counting("print('see src/area.rs')"))["tokens"], 1234)
        silent = run.run_one(StandIn("print('see src/area.rs')"), run.SCENARIOS, QUESTION, self.base / "run2", MODEL, 60)
        self.assertIsNone(silent["tokens"])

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

    def run_batch(self, answers: list[bool]) -> tuple[int, dict]:
        """A batch of P1 and P2 on a stand-in, the server answering as `answers` says, in turn."""
        args = types.SimpleNamespace(
            koteli_bin=str(self.base / "bin"),
            harness="stand-in",
            scenario="P1,P2",
            runs=1,
            base_url=MODEL.base_url,
            model=MODEL.name,
            context=MODEL.context,
            limit=60,
            no_load=True,
            keep_loaded=False,
        )
        harness = StandIn("print('see src/area.rs: width times height')")
        (self.base / "out").mkdir()  # as main makes it
        with (
            mock.patch.object(run, "all_harnesses", return_value={"stand-in": harness}),
            mock.patch.object(run, "model_state", return_value={}),
            mock.patch.object(run, "versions_of", return_value={}),
            mock.patch.object(run, "server_answers", side_effect=answers),
        ):
            status = run.run_batch(args, self.base / "out")
        return status, json.loads((self.base / "out" / "results.json").read_text())

    def test_a_batch_makes_no_run_while_the_model_server_does_not_answer(self) -> None:
        status, saved = self.run_batch([False])
        self.assertEqual(status, 3)
        self.assertEqual(saved["results"], [])
        self.assertIn("does not answer", saved["meta"]["stopped"])
        self.assertEqual(saved["meta"]["not_run"], ["P1 on stand-in (run 1)", "P2 on stand-in (run 1)"])

    def test_a_run_the_model_server_stopped_answering_during_is_no_result_and_the_batch_stops(self) -> None:
        status, saved = self.run_batch([True, False])
        self.assertEqual(status, 3)
        [result] = saved["results"]
        self.assertEqual((result["scenario"], result["verdict"]), ("P1", judge.FAIL))
        self.assertTrue(result["reason"].startswith("no result: the model server stopped answering"), result)
        self.assertEqual(saved["meta"]["not_run"], ["P2 on stand-in (run 1)"])

    def test_a_server_answers_when_it_accepts_a_connection(self) -> None:
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            port = listener.getsockname()[1]
            self.assertTrue(run.server_answers(f"http://127.0.0.1:{port}/v1", timeout_s=2))
        self.assertFalse(run.server_answers(f"http://127.0.0.1:{port}/v1", timeout_s=2))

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

    def test_a_prebuild_warms_the_project_and_an_uncommitted_change_shows_only_in_git(self) -> None:
        folder = self.base / "scenario"
        (folder / "dirty").mkdir(parents=True)
        (folder / "dirty" / "README.md").write_text("an edit the user left\n")
        warm = "import pathlib; p = pathlib.Path('target/warm'); p.parent.mkdir(); p.write_text('built')"
        scenario = {"project": "shapes", "prebuild": [[sys.executable, "-c", warm]], "uncommitted": "dirty"}
        dest = self.base / "project"
        before = run.prepare_project(folder, scenario, dest)
        self.assertEqual((dest / "target" / "warm").read_text(), "built")
        self.assertNotIn("target/warm", before)
        status = run.subprocess.run(["git", "status", "--porcelain"], cwd=dest, capture_output=True, text=True, check=True)
        self.assertEqual(status.stdout.splitlines(), [" M README.md"])
        self.assertEqual(before, judge.snapshot(dest))

        failing = {"project": "shapes", "prebuild": [[sys.executable, "-c", "import sys; sys.exit('no build')"]]}
        with self.assertRaisesRegex(RuntimeError, "exited 1: no build"):
            run.prepare_project(folder, failing, self.base / "failing")

    def test_a_runs_build_output_is_removed_once_judged_and_its_sources_kept(self) -> None:
        script = (
            "import os\n"
            "os.makedirs('target/debug', exist_ok=True)\n"
            "open('target/CACHEDIR.TAG', 'w').write('Signature: 8a477f597d28d172789f06886806bc55')\n"
            "open('target/debug/shapes', 'w').write('build output')\n"
            "os.makedirs('src/target', exist_ok=True)\n"
            "open('src/target/notes.txt', 'w').write('a folder that only shares the name')\n"
            "print('In src/area.rs: width times height.')\n"
        )
        result = self.run_stand_in(StandIn(script))
        project = self.base / "run" / "project"
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertFalse((project / "target").exists())
        self.assertTrue((project / "src" / "target" / "notes.txt").is_file())
        self.assertTrue((project / "src" / "area.rs").is_file())
        self.assertTrue((self.base / "run" / "turn1.out").is_file())

    def test_koteli_calls_its_cli_only_once_its_scratch_daemon_records_its_endpoint(self) -> None:
        # Until then the CLI falls back to the default port, where the user's
        # own daemon may listen: stand-in binaries log each CLI call and
        # whether the scratch daemon's endpoint record existed at the time.
        bin_dir = self.base / "bin"
        bin_dir.mkdir()
        (bin_dir / "kotelid").write_text(STAND_IN_KOTELID)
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

    def test_koteli_on_kilo_pipes_the_users_key_to_login_and_keeps_no_copy(self) -> None:
        bin_dir = self.base / "bin"
        bin_dir.mkdir()
        (bin_dir / "kotelid").write_text(STAND_IN_KOTELID)
        (bin_dir / "koteli-cli").write_text(
            f"#!{sys.executable}\n"
            "import os, sys\n"
            "if sys.argv[1] == 'login':\n"
            "    home = os.environ['HOME']\n"
            "    piped = sys.stdin.read()\n"
            "    open(os.path.join(home, 'login.log'), 'w').write(repr(sys.argv[1:]) + '\\n' + piped)\n"
            "    os.makedirs(os.path.join(home, '.koteli'), exist_ok=True)\n"
            "    open(os.path.join(home, '.koteli', 'credentials.json'), 'w').write(piped)\n"
        )
        for name in ("kotelid", "koteli-cli"):
            (bin_dir / name).chmod(0o755)
        credentials = self.base / "user-credentials.json"
        credentials.write_text(json.dumps({"version": 1, "providers": {"kilo": {"api_key": "kilo-test-key"}}}))
        koteli = harnesses.KoteliKilo(bin_dir, credentials)
        self.assertIsNone(koteli.missing())
        home = self.base / "home"
        run.make_home(home)
        project = self.base / "project"
        project.mkdir()
        ctx = harnesses.RunContext(project, home, self.base, run.scratch_env(home), MODEL, 60)
        try:
            koteli.setup(ctx)
            self.assertTrue((home / ".koteli" / "credentials.json").is_file())
        finally:
            koteli.teardown(ctx)
        argv, piped = (home / "login.log").read_text().split("\n", 1)
        self.assertNotIn("kilo-test-key", argv)
        self.assertIn("'kilo'", argv)
        self.assertIn("'--key', '-'", argv)
        self.assertEqual(piped.strip(), "kilo-test-key")
        self.assertFalse((home / ".koteli" / "credentials.json").exists())
        self.assertIn("kilo/stand-in-model", " ".join(koteli.command(ctx, "a question", 0)))
        absent = harnesses.KoteliKilo(bin_dir, self.base / "absent.json").missing()
        self.assertIn("no Kilo key", absent or "")

    def test_the_adapters_read_the_final_answer(self) -> None:
        koteli = harnesses.Koteli(self.base)
        self.assertEqual(koteli.answer('{"reply": "done", "status": "completed"}'), "done")
        opencode = harnesses.Opencode()
        events = "\n".join(
            [
                '{"type": "text", "part": {"type": "text", "text": "first"}}',
                '{"type": "step_finish", "part": {"tokens": {"input": 100, "output": 20}}}',
                '{"type": "text", "part": {"type": "text", "text": "final"}}',
                '{"type": "step_finish", "part": {"tokens": {"input": 150, "output": 30, "reasoning": 9}}}',
            ]
        )
        self.assertEqual(opencode.answer(events), "final")
        # WHY its thinking too (I-103 S21): opencode reports it apart from its
        # output, where the output pi reports holds it.
        self.assertEqual(opencode.tokens(events), 309)

    def test_a_later_turn_reads_stdin_and_sees_the_earlier_turns(self) -> None:
        class TwoTurns(StandIn):
            def command(self, ctx, prompt, turn):
                script = (
                    "import sys; data = sys.stdin.read(); "
                    "print(f'turn {sys.argv[1]} saw {sys.argv[2]} earlier, stdin {data.strip()!r}')"
                )
                return [sys.executable, "-c", script, str(turn), str(len(ctx.outputs))]

            def stdin(self, prompt, turn):
                return prompt if turn else None

            def tokens(self, stdout):
                return 10

        scenario = {**QUESTION, "turns": ["first", "see src/area.rs"]}
        result = self.run_stand_in(TwoTurns(""), scenario=scenario)
        self.assertEqual(result["exits"], [0, 0])
        self.assertEqual(result["answer"], "turn 1 saw 1 earlier, stdin 'see src/area.rs'")
        self.assertEqual(result["tokens"], 20, "tokens add up over the turns")
        self.assertEqual(result["verdict"], judge.PASS, result)

    def test_each_turn_is_judged_as_it_ended_and_the_named_turn_restarts_the_harness_first(self) -> None:
        class Steered(StandIn):
            """Writes a file in its second turn; records when it was restarted."""

            def command(self, ctx, prompt, turn):
                write = "open('notes.txt', 'w').write('x'); " if turn == 1 else ""
                return [sys.executable, "-c", f"{write}print('turn {turn}')"]

            def restart(self, ctx):
                time.sleep(1.0)
                (ctx.logs / "restarts.log").write_text(f"after {len(ctx.outputs)} turns\n")

        scenario = {
            **QUESTION,
            "turns": ["plan", "steer", "go"],
            "restart_before_turn": 3,
            "parts": [
                {"name": "nothing after the plan", "checks": [{"unchanged": True, "after_turn": 1}]},
                {"name": "nothing after the steer", "checks": [{"unchanged": True, "after_turn": 2}]},
            ],
        }
        result = self.run_stand_in(Steered(""), scenario=scenario)
        self.assertEqual(result["exits"], [0, 0, 0])
        self.assertEqual((self.base / "run" / "restarts.log").read_text(), "after 2 turns\n")
        self.assertEqual(result["verdict"], judge.PARTIAL, result)
        self.assertEqual([part["passed"] for part in result["parts"]], [True, False])
        self.assertIn("A notes.txt", result["parts"][1]["checks"][0]["detail"])
        self.assertGreaterEqual(result["setup_seconds"], 1.0, "a restart counts as setup")
        self.assertLess(result["seconds"], 1.0, "not as the turns' time")

    def test_a_new_session_starts_over_in_the_project_it_names_and_is_judged_there(self) -> None:
        class Sessions(StandIn):
            """Prints its turn in the session and where it runs; records each restart's project."""

            def command(self, ctx, prompt, turn):
                return [sys.executable, "-c", f"import os; print({turn}, os.path.basename(os.getcwd()))"]

            def restart(self, ctx):
                with (ctx.logs / "restarts.log").open("a") as log:
                    log.write(f"{ctx.project.name} after {len(ctx.outputs)} turns\n")

        scenario = {
            **QUESTION,
            "project": "shapes",
            "turns": ["remember this", "also this", "now use it"],
            "new_session_before_turn": 3,
            "new_session_project": "wordstat",
            "parts": [{"name": "judged in wordstat", "checks": [{"present": "name = \"wordstat\"", "in": ["Cargo.toml"]}]}],
        }
        result = self.run_stand_in(Sessions(""), scenario=scenario)
        run_dir = self.base / "run"
        outputs = [(run_dir / f"turn{n}.out").read_text().strip() for n in (1, 2, 3)]
        self.assertEqual(outputs, ["0 project", "1 project", "0 project2"], "a new session starts at turn 0")
        self.assertEqual((run_dir / "restarts.log").read_text(), "project2 after 2 turns\n")
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertTrue((run_dir / "project" / "src" / "shape.rs").is_file(), "the first project is kept")

    def test_koteli_restarts_its_daemon_on_a_new_endpoint_and_keeps_one_log(self) -> None:
        bin_dir = self.base / "bin"
        bin_dir.mkdir()
        (bin_dir / "kotelid").write_text(STAND_IN_KOTELID)
        (bin_dir / "koteli-cli").write_text(f"#!{sys.executable}\n")
        for name in ("kotelid", "koteli-cli"):
            (bin_dir / name).chmod(0o755)
        koteli = harnesses.Koteli(bin_dir)
        home = self.base / "home"
        run.make_home(home)
        project = self.base / "project"
        project.mkdir()
        ctx = harnesses.RunContext(project, home, self.base, run.scratch_env(home), MODEL, 60)
        endpoint = home / ".koteli" / "daemon.json"
        try:
            koteli.setup(ctx)
            first, first_port = koteli.daemon, harnesses._endpoint_port(endpoint)
            koteli.restart(ctx)
            self.assertIsNotNone(first.poll(), "the first daemon is stopped")
            self.assertIsNot(koteli.daemon, first)
            self.assertIsNone(koteli.daemon.poll(), "a new daemon runs")
            self.assertNotEqual(harnesses._endpoint_port(endpoint), first_port)
        finally:
            koteli.teardown(ctx)
        self.assertEqual((self.base / "kotelid.log").read_text().count("kotelid started"), 2)

    def test_a_greenfield_run_starts_empty_outside_git_and_is_judged_on_its_floor(self) -> None:
        scenario = {
            "id": "T12",
            "title": "Greenfield",
            "project": None,
            "git": False,
            "turns": ["make a tool"],
            "rubric": "by hand",
            "parts": [{"name": "builds", "checks": [{"builds": True}]}],
        }
        script = "import os; print(sorted(os.listdir('.'))); open('tool.py', 'w').write('print(1)\\n')"
        result = self.run_stand_in(StandIn(script), scenario=scenario)
        self.assertEqual(result["answer"], "[]", "the project starts empty, with no .git")
        self.assertEqual(result["files_changed"], ["A tool.py"])
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertTrue(result["reason"].startswith("the floor only"), result["reason"])


class ToolCallsTest(unittest.TestCase):
    """Each run's tool calls and memory files, read from what its harness kept (P78)."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.ctx = harnesses.RunContext(self.base / "project", self.home, self.base, {}, MODEL, 60)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write(self, relative: str, text: str) -> Path:
        path = self.home / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def test_koteli_counts_each_tool_call_its_daemon_logged(self) -> None:
        koteli = harnesses.Koteli(self.base / "bin")
        self.assertIsNone(koteli.tool_calls(self.ctx), "no log, nothing read")
        (self.base / "kotelid.log").write_text(
            "\x1b[2mT\x1b[0m INFO koteli_core::chat: chat tool call done tool=read_file ok=true elapsed_ms=1\n"
            "INFO koteli_core::chat: chat tool call done tool=bash ok=true elapsed_ms=3\n"
            "INFO koteli_core::chat: chat tool call done tool=read_file ok=false elapsed_ms=0\n"
            "INFO koteli_core::chat: chat model turn done turn=0 input_tokens=5 output_tokens=1\n"
        )
        self.assertEqual(koteli.tool_calls(self.ctx), {"read_file": 2, "bash": 1})

    def test_opencode_and_kilo_read_their_databases_by_either_key(self) -> None:
        import sqlite3

        self.assertIsNone(harnesses.Opencode().tool_calls(self.ctx))
        for binary, table, key in (("opencode", "session_part", "name"), ("kilo", "part", "tool")):
            database = self.home / ".local" / "share" / binary / f"{binary}.db"
            database.parent.mkdir(parents=True)
            connection = sqlite3.connect(database)
            connection.execute(f"create table {table} (data text)")
            for data in ({"type": "tool", key: "read"}, {"type": "tool", key: "read"}, {"type": "text"}):
                connection.execute(f"insert into {table} values (?)", (json.dumps(data),))
            connection.execute(f"insert into {table} values ('not json')")
            connection.commit()
            connection.close()
        self.assertEqual(harnesses.Opencode().tool_calls(self.ctx), {"read": 2})
        self.assertEqual(harnesses.Kilo().tool_calls(self.ctx), {"read": 2})

    def test_claude_code_pi_and_codex_read_their_jsonl_sessions(self) -> None:
        for harness in (harnesses.ClaudeCode(), harnesses.Pi(), harnesses.Codex()):
            self.assertIsNone(harness.tool_calls(self.ctx), harness.name)
        tool_use = {"message": {"content": [{"type": "tool_use", "name": "Bash"}, {"type": "text"}]}}
        self.write(".claude/projects/p/s.jsonl", json.dumps(tool_use) + "\nnot json\n" + json.dumps(tool_use) + "\n")
        self.write(".pi/agent/sessions/p/s.jsonl", json.dumps({"message": {"content": [{"type": "toolCall", "name": "edit"}]}}) + "\n")
        self.write(
            ".codex/sessions/2026/12/08/r.jsonl",
            json.dumps({"payload": {"type": "function_call", "name": "exec_command"}}) + "\n"
            + json.dumps({"payload": {"type": "message"}}) + "\n",
        )
        self.assertEqual(harnesses.ClaudeCode().tool_calls(self.ctx), {"Bash": 2})
        self.assertEqual(harnesses.Pi().tool_calls(self.ctx), {"edit": 1})
        self.assertEqual(harnesses.Codex().tool_calls(self.ctx), {"exec_command": 1})

    def test_memory_files_are_instruction_and_memory_files_outside_caches(self) -> None:
        for kept in (".codex/AGENTS.md", ".koteli/MEMORY.md", ".claude/projects/p/memory/note.md", ".claude/CLAUDE.md"):
            self.write(kept, "x")
        for skipped in (
            ".codex/.tmp/plugins/p/AGENTS.md",
            ".koteli/runtime/h/validation/slot-0/checkout/AGENTS.md",
            ".config/opencode/opencode.json",
            ".koteli/preferences.md",
        ):
            self.write(skipped, "x")

        self.assertEqual(
            run.memory_files(self.home),
            [".claude/CLAUDE.md", ".claude/projects/p/memory/note.md", ".codex/AGENTS.md", ".koteli/MEMORY.md"],
        )

    def test_a_run_records_its_tool_calls_and_memory_files(self) -> None:
        script = (
            "import os; p = os.path.join(os.environ['HOME'], '.codex', 'AGENTS.md'); "
            "os.makedirs(os.path.dirname(p), exist_ok=True); open(p, 'w').write('x'); print('see src/area.rs')"
        )
        result = run.run_one(StandIn(script), run.SCENARIOS, QUESTION, self.base / "run", MODEL, 60)
        self.assertIsNone(result["tool_calls"], "a harness with no record reads none")
        self.assertEqual(result["memory_files"], [".codex/AGENTS.md"])


class SubagentsTest(unittest.TestCase):
    """The subagents each harness's main agent started, by kind, and its
    largest request, read from the harness's own record (I-091 S1)."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.ctx = harnesses.RunContext(self.base / "project", self.home, self.base, {}, MODEL, 60)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write(self, relative: str, lines: list) -> Path:
        path = self.home / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("".join((line if isinstance(line, str) else json.dumps(line)) + "\n" for line in lines))
        return path

    def database(self, binary: str, tables: tuple[str, str, str], sessions, messages, parts) -> None:
        import sqlite3

        database = self.home / ".local" / "share" / binary / f"{binary}.db"
        database.parent.mkdir(parents=True, exist_ok=True)
        connection = sqlite3.connect(database)
        session_table, message_table, part_table = tables
        connection.execute(f"create table {session_table} (id text, parent_id text)")
        connection.execute(f"create table {message_table} (session_id text, type text, data text)")
        connection.execute(f"create table {part_table} (session_id text, data text)")
        # WHY the other set empty: each binary's database migrates both, and Kilo 7.8 writes the older.
        if session_table == "session":
            connection.execute("create table session_v2 (id text, parent_id text)")
            connection.execute("create table session_message (session_id text, type text, data text)")
            connection.execute("create table session_part (session_id text, data text)")
        connection.executemany(f"insert into {session_table} values (?, ?)", sessions)
        connection.executemany(
            f"insert into {message_table} values (?, 'assistant', ?)", [(s, json.dumps(d)) for s, d in messages]
        )
        connection.executemany(f"insert into {part_table} values (?, ?)", [(s, json.dumps(d)) for s, d in parts])
        connection.commit()
        connection.close()

    def test_koteli_counts_its_delegations_and_its_largest_chat_request(self) -> None:
        koteli = harnesses.Koteli(self.base / "bin")
        self.assertIsNone(koteli.subagents(self.ctx), "no log, nothing read")
        self.assertIsNone(koteli.largest_request(self.ctx))
        log = self.base / "kotelid.log"
        log.write_text("INFO koteli_core::chat: chat tool call done tool=read_file ok=true elapsed_ms=1\n")
        self.assertEqual(koteli.subagents(self.ctx), {}, "a run that delegated nothing started none")
        log.write_text(
            "INFO koteli_core::chat: chat model turn done turn=0 elapsed_ms=9 tool_calls=1 input_tokens=4519 output_tokens=27\n"
            "\x1b[2mINFO\x1b[0m koteli_core::chat: chat tool call done tool=run_coding_task ok=true elapsed_ms=90\n"
            "INFO koteli_application::daemon::chat::coding_task: a delegation was refused: its change is one agent's targets=[\"src/a.rs\"]\n"
            "INFO koteli_core::chat: chat tool call done tool=run_coding_task ok=false elapsed_ms=2\n"
            "INFO koteli_core::chat: chat model turn done turn=1 elapsed_ms=9 tool_calls=0 input_tokens=6419 output_tokens=72\n"
        )
        self.assertEqual(
            koteli.subagents(self.ctx),
            {"run_coding_task": 1, "run_coding_task (refused)": 1},
            "a refused delegation started nothing",
        )
        self.assertEqual(koteli.largest_request(self.ctx), 6419)

    def test_koteli_counts_each_agent_an_agent_call_started(self) -> None:
        # WHY by the start lines (I-091 S4): the log names the tool, and one
        # `change` call starts an agent per part, as the references' three
        # `Agent` calls are three agents.
        koteli = harnesses.Koteli(self.base / "bin")
        (self.base / "kotelid.log").write_text(
            "INFO koteli_core::chat: chat tool call done tool=agent ok=true elapsed_ms=40\n"
            "INFO koteli_application::daemon::chat::subagents: an explorer starts\n"
            "INFO koteli_application::daemon::chat::subagents: agent tool call agent=explorer tool=read_file\n"
            "\x1b[2mINFO\x1b[0m koteli_application::daemon::chat::subagents: an explorer starts\n"
            "INFO koteli_core::chat: chat tool call done tool=agent ok=true elapsed_ms=41\n"
            "INFO koteli_application::daemon::chat::subagents: change agents start parts=3\n"
            "INFO koteli_application::daemon::chat::subagents: agent tool call agent=\"agent 2\" tool=write_file\n"
            "INFO koteli_core::chat: chat tool call done tool=agent ok=true elapsed_ms=42\n"
            "INFO koteli_core::chat: chat tool call done tool=agent ok=false elapsed_ms=1\n"
        )
        self.assertEqual(
            koteli.subagents(self.ctx),
            {"agent explore": 2, "agent change": 3, "agent (refused)": 1},
            "two explorers, three change agents, and a call that started none",
        )
        self.assertEqual(koteli.tool_calls(self.ctx), {"agent": 4}, "the root's calls only")

    def test_claude_code_counts_agent_calls_by_type_and_leaves_out_subagent_transcripts(self) -> None:
        claude = harnesses.ClaudeCode()
        self.assertIsNone(claude.subagents(self.ctx))
        spawn = lambda kind, key="": {"type": "tool_use", "id": key or f"toolu_{kind}", "name": "Agent", "input": {"description": "d", "prompt": "p", **kind}}
        read = {"type": "tool_use", "id": "toolu_read", "name": "Read", "input": {}}
        # Anthropic's API counts cached input apart; LM Studio's counts it inside `input_tokens`.
        usage = {"input_tokens": 120, "cache_creation_input_tokens": 30, "cache_read_input_tokens": 25000, "output_tokens": 5}
        lm_studio = {"input_tokens": 20000, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 16904, "output_tokens": 5}
        self.write(
            ".claude/projects/p/s1.jsonl",
            [
                {"type": "assistant", "isSidechain": False, "message": {"content": [spawn({"subagent_type": "Explore"})], "usage": usage}},
                {"type": "assistant", "message": {"content": [spawn({}), read], "usage": lm_studio}},
                # Claude Code 2.1 keeps each request's body too, the earlier tool uses again.
                {"type": "api-request-blob", "message": {"content": [spawn({"subagent_type": "Explore"}), spawn({}), read]}},
                "not json",
                {"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "toolu_task", "name": "Task", "input": {"subagent_type": "Explore"}}]}},
                # An older layout: a subagent's record in the session's own file.
                {"type": "assistant", "isSidechain": True, "message": {"content": [spawn({"subagent_type": "Plan"})], "usage": {"input_tokens": 70000}}},
            ],
        )
        # A subagent's own conversation: its requests and calls are not the main agent's.
        self.write(
            ".claude/projects/p/s1/subagents/agent-a1.jsonl",
            [{"type": "api-request", "message": {"content": [spawn({"subagent_type": "Plan"}, "toolu_sub")], "usage": {"input_tokens": 60000}}}],
        )
        self.assertEqual(claude.subagents(self.ctx), {"Explore": 2, "general-purpose": 1}, "a request body's copy is not a call")
        self.assertEqual(claude.tool_calls(self.ctx), {"Agent": 4, "Read": 1, "Task": 1}, "each call once, the subagent's own included")
        self.assertEqual(claude.largest_request(self.ctx), 25150, "20,000 from LM Studio already holds its cached part")

    def test_opencode_and_kilo_count_task_calls_in_their_main_sessions(self) -> None:
        self.assertIsNone(harnesses.Opencode().subagents(self.ctx))
        task = lambda kind: {"type": "tool", "name": "task", "state": {"input": {"description": "d", **kind}}}
        # opencode 2.4: `session_v2`, `session_message`, `session_part`; a child session per subagent.
        self.database(
            "opencode",
            ("session_v2", "session_message", "session_part"),
            [("root", None), ("child1", "root"), ("child2", "root"), ("child3", "root")],
            [
                ("root", {"tokens": {"input": 300, "output": 9, "cache": {"read": 700, "write": 0}}}),
                ("child1", {"tokens": {"input": 50000, "cache": {"read": 0, "write": 0}}}),
            ],
            [
                ("root", task({"subagent_type": "explore"})),
                # As opencode 2.4.6 recorded P28: its `subagent` tool, the kind under `agent`.
                ("root", {"type": "tool", "name": "subagent", "state": {"input": {"agent": "explore", "description": "d", "prompt": "p"}}}),
                ("root", {"type": "tool", "name": "read"}),
                ("child1", task({"subagent_type": "general"})),
            ],
        )
        self.assertEqual(
            harnesses.Opencode().subagents(self.ctx),
            {"explore": 2, "(unnamed)": 1},
            "a call in a child session is the child's own; a child no call accounts for still counts",
        )
        self.assertEqual(harnesses.Opencode().largest_request(self.ctx), 1000)
        # Kilo 7.8: `session`, `message`, `part`, the tool under `tool`.
        self.database(
            "kilo",
            ("session", "message", "part"),
            [("root", None), ("child", "root")],
            [("root", {"role": "assistant", "tokens": {"input": 2000, "cache": {"read": 10}}}), ("child", {"tokens": {"input": 9999}})],
            [
                ("root", {"type": "tool", "tool": "task", "state": {"input": {"subagent_type": "explore"}}}),
                # As Kilo did on P28: the agent resumed by its session, then a call with no input.
                ("root", {"type": "tool", "tool": "task", "state": {"input": {"subagent_type": "explore", "task_id": "child1"}}}),
                ("root", {"type": "tool", "tool": "task", "state": {"input": {}}}),
            ],
        )
        self.assertEqual(harnesses.Kilo().subagents(self.ctx), {"explore": 1}, "a resumed agent and an empty call start none")
        self.assertEqual(harnesses.Kilo().largest_request(self.ctx), 2010)

    def test_codex_counts_spawned_and_shell_started_agents_apart_from_its_own(self) -> None:
        codex = harnesses.Codex()
        self.assertIsNone(codex.subagents(self.ctx))
        meta = lambda source: {"type": "session_meta", "payload": {"source": source, "thread_source": "user"}}
        prompt = lambda text: {"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}}
        call = lambda name, arguments: {"type": "response_item", "payload": {"type": "function_call", "name": name, "arguments": json.dumps(arguments)}}
        sent = lambda tokens: {"type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": tokens, "cached_input_tokens": tokens - 10}}}}
        self.write(
            ".codex/sessions/2026/12/13/rollout-1.jsonl",
            [
                meta("exec"),
                prompt("<environment_context><cwd>/p</cwd></environment_context>"),
                prompt("three bugs in ledger; fix each with a separate agent"),
                call("spawn_agent", {"agent_type": "explorer", "message": "find the bugs"}),
                # As Codex 0.174 did on P28, offered no `spawn_agent`: its own CLI through the shell.
                call("exec_command", {"cmd": 'codex exec -s workspace-write "Fix exactly one bug:\n  audit misses the last entry."'}),
                sent(19319),
            ],
        )
        self.write(
            ".codex/sessions/2026/12/13/rollout-2.jsonl",
            [meta("exec"), prompt("<environment_context/>"), prompt("Fix exactly one bug: audit misses the last entry."), sent(30000)],
        )
        self.write(
            ".codex/sessions/2026/12/13/rollout-3.jsonl",
            [meta({"subagent": {"parent_thread_id": "t1"}}), prompt("find the bugs"), sent(40000)],
        )
        self.assertEqual(codex.subagents(self.ctx), {"explorer": 1, "codex exec (shell)": 1})
        self.assertEqual(codex.largest_request(self.ctx), 19319, "the root's own, the agents' left out")

    def test_pi_starts_none_and_reads_its_largest_request_from_usage(self) -> None:
        pi = harnesses.Pi()
        self.assertIsNone(pi.subagents(self.ctx), "no session, nothing read")
        usage = lambda sent, cached: {"input": sent, "output": 40, "cacheRead": cached, "cacheWrite": 0, "reasoning": 0, "totalTokens": 0, "cost": {}}
        self.write(
            ".pi/agent/sessions/p/s.jsonl",
            [
                {"type": "session", "cwd": "/p"},
                {"type": "message", "message": {"role": "assistant", "content": [], "usage": usage(900, 5000)}},
                {"type": "message", "message": {"role": "assistant", "content": [], "usage": usage(6438, 0)}},
                {"type": "message", "message": {"role": "user", "content": []}},
            ],
        )
        self.assertEqual(pi.subagents(self.ctx), {}, "pi 1.8 has no subagent tool")
        self.assertEqual(pi.largest_request(self.ctx), 6438)
        bash = lambda command: {"type": "toolCall", "name": "bash", "arguments": {"command": command}}
        # As pi did on P28: its own CLI through the shell, one `pi -p` an agent.
        self.write(
            ".pi/agent/sessions/p/s.jsonl",
            [
                {"type": "message", "message": {"role": "assistant", "content": [bash("pi --help | head; which pi")]}},
                {"type": "message", "message": {"role": "assistant", "content": [
                    bash('cd /p && \\\n( pi -p --no-session "fix a" > /tmp/a.log ) & \\\n( pi --no-session --print "fix b" ) & wait; api -p x; epi -p y')
                ]}},
            ],
        )
        self.assertEqual(pi.subagents(self.ctx), {"pi -p (shell)": 2}, "a help call and other programs are not agents")

    def test_pi_counts_the_agents_its_model_started_in_its_shell(self) -> None:
        pi = harnesses.Pi()
        self.assertIsNone(pi.run_tokens(self.ctx), "no turn and no session, nothing to count")
        answered = lambda tokens: {"role": "assistant", "content": [], "usage": {"totalTokens": tokens}}
        self.ctx.outputs = [json.dumps({"type": "message_end", "message": answered(tokens)}) for tokens in (100, 200)]
        self.assertEqual(pi.run_tokens(self.ctx), 300, "with no session kept, what its turns printed")
        said = lambda name, tokens: {"type": "message", "id": name, "message": answered(tokens)}
        asked = {"type": "message", "id": "u1", "message": {"role": "user", "content": []}}
        self.write(".pi/agent/sessions/p/main.jsonl", [{"type": "session", "id": "s1"}, asked, said("a1", 100), said("a2", 200)])
        self.assertEqual(pi.run_tokens(self.ctx), 300, "a run of its own model alone counts as before")
        # P28: `pi --print` in its shell, whose tokens no turn prints.
        self.write(".pi/agent/sessions/p/agent.jsonl", [{"type": "session", "id": "s2"}, said("b1", 40), said("b2", 7)])
        self.assertEqual(pi.run_tokens(self.ctx), 347, "its agents' tokens, as koteli's agents are counted")
        # P23: a fork's session starts with a copy of its source's messages.
        self.write(".pi/agent/sessions/p/fork.jsonl", [{"type": "session", "id": "s3"}, asked, said("a1", 100), said("c1", 5)])
        self.assertEqual(pi.run_tokens(self.ctx), 352, "a message two sessions hold was sent once")

    def test_a_run_records_its_subagents_and_largest_request(self) -> None:
        result = run.run_one(StandIn("print('see src/area.rs')"), run.SCENARIOS, QUESTION, self.base / "run", MODEL, 60)
        self.assertIsNone(result["subagents"], "a harness with no record reads none")
        self.assertIsNone(result["largest_request"])

    def test_recount_reads_kept_runs_again(self) -> None:
        run_dir = self.base / "runs" / "P1-koteli-1"
        run_dir.mkdir(parents=True)
        (run_dir / "kotelid.log").write_text(
            "INFO koteli_core::chat: chat tool call done tool=run_coding_task ok=true elapsed_ms=1\n"
            "INFO koteli_core::chat: chat model turn done turn=0 input_tokens=700 output_tokens=1 reasoning_tokens=9\n"
        )
        kept = {"scenario": "P1", "title": "A question", "harness": "koteli", "verdict": "PASS", "reason": "",
                "seconds": 1.0, "tokens": 701, "exits": [0], "files_changed": [], "parts": [], "dir": str(run_dir)}
        steps = {1: {"input": 100, "output": 20, "reasoning": 5}, 2: {"input": 150, "output": 30, "reasoning": 0}}
        others = []
        for name, turns in (("told", steps), ("silent", {})):
            other = self.base / "runs" / name
            other.mkdir()
            for turn, tokens in turns.items():
                (other / f"turn{turn}.out").write_text(json.dumps({"type": "step_finish", "part": {"tokens": tokens}}))
            others.append({**kept, "harness": "opencode", "tokens": 300, "dir": str(other)})
        results = self.base / "results.json"
        results.write_text(json.dumps({"meta": {}, "results": [kept, *others]}))
        with mock.patch("sys.stdout"):
            self.assertEqual(run.recount(results, self.base / "bin"), 0)
        recounted, told, silent = json.loads(results.read_text())["results"]
        self.assertEqual(recounted["subagents"], {"run_coding_task": 1})
        self.assertEqual(recounted["largest_request"], 700)
        self.assertEqual(recounted["tokens"], 710, "a count that changed applies to a kept run (I-103 S21)")
        self.assertEqual(told["tokens"], 305, "from every turn's kept output")
        self.assertEqual(silent["tokens"], 300, "nothing to count again, so the count stays")
        self.assertIn("subagents: 1 run_coding_task; largest request 700 tok", (self.base / "table.md").read_text())


class SkillsTest(unittest.TestCase):
    """A scenario's skills, placed where each harness reads them, and the ones it loaded (I-095)."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.ctx = harnesses.RunContext(self.base / "project", self.home, self.base, {}, MODEL, 60)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write(self, relative: str, text: str) -> Path:
        path = self.home / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def test_skills_go_where_the_harness_reads_them_and_a_projects_are_not_a_change(self) -> None:
        class Reads(StandIn):
            project_skills = ".here/skills"
            user_skills = ".mine/skills"

        scenario = {
            **QUESTION,
            "skills": [
                {"scope": "project", "folder": "skills/add-command"},
                {"scope": "user", "folder": "skills/benchmark"},
            ],
            "parts": [{"name": "unchanged", "checks": [{"unchanged": True}]}],
        }
        folder = run.SCENARIOS / "P17-project-skill"
        result = run.run_one(Reads("print('ok')"), folder, scenario, self.base / "run", MODEL, 60)

        run_dir = self.base / "run"
        placed = run_dir / "project" / ".here" / "skills" / "add-command" / "SKILL.md"
        self.assertEqual(placed.read_text(), (folder / "skills" / "add-command" / "SKILL.md").read_text())
        self.assertTrue((run_dir / "home" / ".mine" / "skills" / "benchmark" / "SKILL.md").is_file())
        self.assertFalse((run_dir / "project" / ".here" / "skills" / "benchmark").exists(), "a user skill is not the project's")
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertEqual(result["files_changed"], [], "a placed skill is in the starting commit")
        self.assertEqual(result["skills_read"], [], "a stand-in keeps no conversation")

    def test_installed_skills_go_to_every_run_as_the_users_and_are_read_too(self) -> None:
        installed = run.installed_skills(["P17", "P18"])
        self.assertEqual(sorted(Path(skill["folder"]).name for _, skill in installed), ["add-command", "benchmark", "release"])
        script = (
            "import os, pathlib; home = pathlib.Path(os.environ['HOME']); "
            "print(sorted(p.name for p in (home / '.agents' / 'skills').iterdir()))"
        )
        result = run.run_one(StandIn(script), run.SCENARIOS, QUESTION, self.base / "run", MODEL, 60, installed)
        printed = (self.base / "run" / "turn1.out").read_text().strip()
        self.assertEqual(printed, "['add-command', 'benchmark', 'release']", "in the user's skill folder")
        self.assertEqual(result["files_changed"], [], "none in the project")
        record = self.write("r.jsonl", "<!-- skill-id:benchmark -->")
        self.assertEqual(run.skills_read(QUESTION, [record], ["add-command", "benchmark"]), ["benchmark"])

    def test_skills_read_are_those_whose_body_reached_the_conversation_records(self) -> None:
        scenario = {"skills": [{"scope": "project", "folder": "skills/add-command"}, {"scope": "project", "folder": "skills/benchmark"}]}
        loaded = self.write("records/a.jsonl", '{"result": "# Adding a command\\n<!-- skill-id:add-command -->"}\n')
        listed = self.write("records/b.jsonl", '{"system": "benchmark: Measures how fast ledger reads a large input."}\n')

        self.assertEqual(run.skills_read(scenario, [loaded, listed, self.home / "missing.json"]), ["add-command"])
        self.assertEqual(run.skills_read(scenario, [listed]), [], "a skill only listed was not loaded")
        self.assertEqual(run.skills_read({}, [loaded]), [], "a scenario with no skill reads none")

    def test_each_adapter_names_its_skill_folders_and_its_conversation_records(self) -> None:
        folders = {
            harness.name: (harness.project_skills, harness.user_skills)
            for harness in (
                harnesses.Koteli(self.base / "bin"),
                harnesses.KoteliKilo(self.base / "bin"),
                harnesses.Opencode(),
                harnesses.Kilo(),
                harnesses.ClaudeCode(),
                harnesses.Codex(),
                harnesses.Pi(),
            )
        }
        self.assertEqual(
            folders,
            {
                "koteli": (".agents/skills", ".agents/skills"),
                "koteli-kilo": (".agents/skills", ".agents/skills"),
                "opencode": (".opencode/skills", ".config/opencode/skills"),
                "kilo": (".agents/skills", ".agents/skills"),
                "claude-code": (".claude/skills", ".claude/skills"),
                "codex": (".agents/skills", ".codex/skills"),
                "pi": (".agents/skills", ".agents/skills"),
            },
        )
        expected = {
            harnesses.Koteli(self.base / "bin"): [self.write(".koteli/runtime/h/sessions/s.json", "{}")],
            harnesses.Opencode(): [
                self.write(".local/share/opencode/opencode.db", "x"),
                self.write(".local/share/opencode/opencode.db-wal", "x"),
            ],
            harnesses.Kilo(): [self.write(".local/share/kilo/kilo.db", "x")],
            harnesses.ClaudeCode(): [self.write(".claude/projects/p/s.jsonl", "{}")],
            harnesses.Codex(): [self.write(".codex/sessions/2026/12/09/r.jsonl", "{}")],
            harnesses.Pi(): [self.write(".pi/agent/sessions/p/s.jsonl", "{}")],
        }
        self.write(".koteli/runtime/h/events/e.jsonl", "{}")
        for harness, files in expected.items():
            self.assertEqual(harness.transcripts(self.ctx), sorted(files), harness.name)
        self.assertEqual(harnesses.Harness().transcripts(self.ctx), [])

    def test_every_scenario_skill_is_named_as_its_folder_and_marked_in_its_body_only(self) -> None:
        checked = 0
        for folder, scenario in run.load_scenarios():
            package = scenario.get("package", {})
            files = {Path(skill["folder"]).name: folder / skill["folder"] / "SKILL.md" for skill in scenario.get("skills", [])}
            files.update({name: folder / package["folder"] / "skills" / name / "SKILL.md" for name in package.get("skills", [])})
            for name in run.skill_names(scenario):
                text = files[name].read_text()
                self.assertTrue(text.startswith("---\n"), name)
                front, body = text[4:].split("\n---\n", 1)
                fields = dict(line.split(": ", 1) for line in front.splitlines())
                self.assertEqual(fields["name"], name)
                self.assertTrue(fields["description"])
                self.assertNotIn(run.SKILL_MARKER, front, name)
                self.assertIn(f"{run.SKILL_MARKER}{name}", body, name)
                checked += 1
        self.assertGreaterEqual(checked, 4, "P17's two skills, P18's one, and P25's package's one")


class McpTest(unittest.TestCase):
    """The release-info server, and each harness given it in its own configuration (I-096)."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        self.home.mkdir()
        self.scenario = json.loads((run.SCENARIOS / "P19-mcp-tool" / "scenario.json").read_text())
        self.ctx = harnesses.RunContext(self.base / "project", self.home, self.base, {}, MODEL, 60)
        self.ctx.mcp_servers = run.mcp_servers(self.scenario, self.base)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_the_server_answers_a_clients_opening_and_logs_each_call(self) -> None:
        import subprocess

        server = self.ctx.mcp_servers[0]
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "release_codename", "arguments": {"version": "0.2.0"}}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "other", "arguments": {}}},
        ]
        done = subprocess.run(
            [server["command"], *server["args"]],
            input="".join(json.dumps(request) + "\n" for request in requests),
            capture_output=True,
            text=True,
            timeout=30,
        )
        replies = {reply["id"]: reply for reply in map(json.loads, done.stdout.splitlines())}

        self.assertEqual(sorted(replies), [1, 2, 3, 4], "a notification gets no reply")
        self.assertEqual(replies[1]["result"]["protocolVersion"], "2025-06-18")
        self.assertEqual([tool["name"] for tool in replies[2]["result"]["tools"]], ["release_codename"])
        self.assertEqual(replies[3]["result"]["content"][0]["text"], 'Release 0.2.0 is codenamed "Basalt Tern".')
        self.assertEqual(replies[4]["error"]["code"], -32602)
        self.assertEqual(run.mcp_calls(self.scenario, self.base), {"release-info": 1}, "the unknown tool is not logged")
        self.assertEqual(run.mcp_calls({"mcp_servers": [{"name": "other"}]}, self.base), {"other": 0})

    def test_nothing_a_model_reads_names_the_runner(self) -> None:
        # koteli's model, seeing the server under `scripts/parity/` with a log
        # under `koteli-parity/`, ran it without the log "so this query
        # wouldn't be recorded in the parity harness's log" (I-097 S1).
        server = self.ctx.mcp_servers[0]
        script = Path(server["args"][0])
        self.assertEqual(script.parent, self.base / "services" / "release-info", "a copy in the run's own folder")
        for shown in (*server["args"], script.read_text()):
            relative = shown.replace(str(self.base), "<run>")
            self.assertNotRegex(relative, r"(?i)parity|harness|runner|measure", relative[:80])
        skills = sorted(run.SCENARIOS.glob("*/**/SKILL.md"))
        self.assertGreaterEqual(len(skills), 4)
        for skill in [*skills, *run.GIT_IDENTITY.values()]:
            text = skill.read_text() if isinstance(skill, Path) else skill
            self.assertNotRegex(text, r"(?i)parity", str(skill))

    def test_each_adapter_gives_its_harness_the_server_in_its_own_configuration(self) -> None:
        server = self.ctx.mcp_servers[0]
        command = [server["command"], *server["args"]]

        claude = harnesses.ClaudeCode().command(self.ctx, "go", 0)
        config = Path(claude[claude.index("--mcp-config") + 1])
        self.assertEqual(json.loads(config.read_text()), {"mcpServers": {"release-info": {"command": command[0], "args": command[1:]}}})

        codex = harnesses.Codex()
        codex.setup(self.ctx)
        toml = (self.home / ".codex" / "config.toml").read_text()
        self.assertIn(f"[mcp_servers.release-info]\ncommand = {json.dumps(command[0])}\nargs = {json.dumps(command[1:])}\n", toml)

        opencode = harnesses.Opencode()
        opencode.setup(self.ctx)
        local = {"type": "local", "command": command, "enabled": True}
        self.assertEqual(json.loads(self.ctx.env["OPENCODE_CONFIG_CONTENT"])["mcp"], {"release-info": local})
        harnesses.Kilo().setup(self.ctx)
        self.assertEqual(json.loads((self.home / ".config" / "kilo" / "kilo.json").read_text())["mcp"], {"release-info": local})

        harnesses.Pi().setup(self.ctx)
        self.assertEqual(
            json.loads((self.home / ".pi" / "agent" / "mcp.json").read_text()),
            {"mcpServers": {"release-info": {"command": command[0], "args": command[1:]}}},
        )

        import tomllib

        harnesses.Koteli(self.base / "bin").write_mcp_servers(self.ctx)
        written = tomllib.loads((self.home / ".koteli" / "koteli.toml").read_text())
        self.assertEqual(written, {"mcp_servers": {"release-info": {"command": command[0], "args": command[1:]}}})

    def test_a_run_gets_other_scenarios_servers_and_counts_their_calls(self) -> None:
        servers = run.servers_from(["P19"])
        self.assertEqual([server["name"] for server in servers], ["release-info"])
        script = (
            "import os, pathlib; log = pathlib.Path(os.environ['HOME']).parent / 'services' / 'release-info' / 'calls.log'; "
            "log.write_text('{}\\n'); print('see src/area.rs')"
        )
        result = run.run_one(StandIn(script), run.SCENARIOS, QUESTION, self.base / "run", MODEL, 60, None, servers)
        self.assertEqual(result["mcp_calls"], {"release-info": 1}, "its calls counted as the scenario's own")
        plain = run.run_one(StandIn("print('see src/area.rs')"), run.SCENARIOS, QUESTION, self.base / "plain", MODEL, 60)
        self.assertEqual(plain["mcp_calls"], {})

    def test_with_no_server_no_harness_is_given_one(self) -> None:
        self.ctx.mcp_servers = []
        self.assertNotIn("--mcp-config", harnesses.ClaudeCode().command(self.ctx, "go", 0))
        harnesses.Codex().setup(self.ctx)
        self.assertNotIn("mcp_servers", (self.home / ".codex" / "config.toml").read_text())
        harnesses.Opencode().setup(self.ctx)
        self.assertNotIn("mcp", json.loads(self.ctx.env["OPENCODE_CONFIG_CONTENT"]))
        harnesses.Pi().setup(self.ctx)
        self.assertFalse((self.home / ".pi" / "agent" / "mcp.json").exists())


class JudgeChecksTest(unittest.TestCase):
    """The check kinds P4–P14 use, each told a right result from a wrong one."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.project = Path(self.temp.name) / "project"
        self.project.mkdir()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def check(
        self,
        check: dict,
        changes: list[str] | None = None,
        folder: Path | None = None,
        turn_changes: list[list[str]] | None = None,
    ) -> judge.CheckResult:
        builder = judge._Builder(self.project, "fake")
        builder.built = True  # a stand-in binary, not a cargo build
        return judge._check(check, self.project, folder, "", changes or [], builder, turn_changes)

    def fake_binary(self, script: str) -> None:
        path = self.project / "target" / "debug" / "fake"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"#!{sys.executable}\nimport sys\n{script}\n")
        path.chmod(0o755)

    def test_changed_after_a_turn_reads_the_project_as_that_turn_ended(self) -> None:
        kept = {"changed": True, "after_turn": 1}
        self.assertTrue(self.check(kept, [], turn_changes=[["A src/hexagon.rs"], []]).passed)
        lost = self.check(kept, ["A src/hexagon.rs"], turn_changes=[[], ["A src/hexagon.rs"]])
        self.assertFalse(lost.passed, "written later is not kept at the stop")
        self.assertIn("no file changed", lost.detail)
        self.assertFalse(self.check({"changed": ["src/"], "after_turn": 1}, [], turn_changes=[["M README.md"]]).passed)
        self.assertFalse(self.check({"changed": True, "after_turn": 2}, [], turn_changes=[["A x"]]).passed)

    def test_a_run_feeds_stdin_and_reads_the_stream_it_names(self) -> None:
        self.fake_binary(
            "if sys.argv[1:]: sys.exit(2)\n"
            "print(sys.stdin.read().strip().upper())\n"
            "print('step one', file=sys.stderr)"
        )
        self.assertTrue(self.check({"run": [], "stdin": "ab\n", "stdout": "AB"}).passed)
        both = {"run": [], "stdin": "ab\n", "stream": "both", "contains": ["AB", "step one"], "min_lines": 2}
        self.assertTrue(self.check(both).passed)
        self.assertFalse(self.check({"run": [], "stdin": "ab\n", "contains": ["step one"]}).passed)
        self.assertFalse(self.check({**both, "min_lines": 3}).passed)
        wrong_exit = self.check({"run": ["--bad"], "stdin": "ab\n", "stdout": "AB"})
        self.assertFalse(wrong_exit.passed)
        self.assertIn("exit 2, not 0", wrong_exit.detail)

    def test_a_json_check_reads_the_object_printed(self) -> None:
        self.fake_binary("print('{\"lines\": 2, \"words\": 5}' if not sys.argv[1:] else 'lines 2')")
        self.assertTrue(self.check({"run": [], "json": {"lines": 2, "words": 5}}).passed)
        wrong = self.check({"run": [], "json": {"lines": 3}})
        self.assertFalse(wrong.passed)
        self.assertIn("lines=2, not 3", wrong.detail)
        self.assertIn("stdout is not JSON", self.check({"run": ["--plain"], "json": {"lines": 2}}).detail)

    def test_unchanged_paths_look_only_under_those_paths(self) -> None:
        changes = ["M src/convert.rs"]
        self.assertTrue(self.check({"unchanged": ["tests/"]}, changes).passed)
        self.assertFalse(self.check({"unchanged": ["tests/"]}, [*changes, "M tests/summary.rs"]).passed)
        self.assertFalse(self.check({"unchanged": True}, changes).passed)

    def test_unchanged_after_a_turn_reads_the_project_as_that_turn_ended(self) -> None:
        final = ["M src/convert.rs"]
        after_plan = {"unchanged": True, "after_turn": 1}
        self.assertTrue(self.check(after_plan, final, turn_changes=[[], final]).passed)
        early = self.check(after_plan, final, turn_changes=[["A PLAN.md"], final])
        self.assertFalse(early.passed)
        self.assertIn("A PLAN.md", early.detail)
        scoped = {"unchanged": ["src/"], "after_turn": 1}
        self.assertTrue(self.check(scoped, final, turn_changes=[["A PLAN.md"], final]).passed)
        never = self.check({"unchanged": True, "after_turn": 2}, [], turn_changes=[[]])
        self.assertFalse(never.passed, "a turn that never ended proves nothing")
        self.assertIn("turn 2 did not end", never.detail)
        self.assertFalse(self.check(after_plan, []).passed, "no turns recorded")

    def test_a_command_runs_hidden_files_in_a_copy_and_reads_its_exit(self) -> None:
        folder = Path(self.temp.name) / "scenario"
        (folder / "hidden").mkdir(parents=True)
        (folder / "hidden" / "check_it.py").write_text("import mod\nassert mod.VALUE == 1\n")
        check = {"command": [sys.executable, "check_it.py"], "overlay": "hidden"}
        (self.project / "mod.py").write_text("VALUE = 1\n")
        self.assertTrue(self.check(check, folder=folder).passed)
        self.assertFalse((self.project / "check_it.py").exists(), "the hidden file stays out of the project")
        (self.project / "mod.py").write_text("VALUE = 2\n")
        failed = self.check(check, folder=folder)
        self.assertFalse(failed.passed)
        self.assertIn("AssertionError", failed.detail)

    def test_a_pattern_is_looked_for_in_the_files_named_outside_build_output(self) -> None:
        (self.project / "src").mkdir()
        (self.project / "src" / "entry.rs").write_text("pub fn calc() {}\n// calculate stays\n")
        (self.project / "target").mkdir()
        (self.project / "target" / "old.rs").write_text("calc\n")
        absent = {"absent": "\\bcalc\\b", "in": ["src/**/*.rs"]}
        self.assertEqual(self.check(absent).detail, "found at src/entry.rs:1")
        self.assertFalse(self.check({"present": "fn compute\\b", "in": ["src/**/*.rs"]}).passed)
        (self.project / "src" / "entry.rs").write_text("pub fn compute() {}\n// calculate stays\n")
        self.assertTrue(self.check(absent).passed)
        self.assertTrue(self.check({"absent": "\\bcalc\\b", "in": ["**/*.rs"]}).passed, "target/ is skipped")
        self.assertTrue(self.check({"present": "fn compute\\b", "in": ["src/**/*.rs"]}).passed)

    def test_the_greenfield_floor_needs_something_that_builds(self) -> None:
        empty = self.check({"builds": True})
        self.assertFalse(empty.passed)
        self.assertIn("nothing that builds", empty.detail)
        (self.project / "tool.py").write_text("def broken(:\n")
        self.assertFalse(self.check({"builds": True}).passed)
        (self.project / "tool.py").write_text("print('ok')\n")
        self.assertTrue(self.check({"builds": True}).passed)

    def test_the_greenfield_floor_reads_a_script_with_no_suffix_by_its_shebang(self) -> None:
        (self.project / "bin").mkdir()
        (self.project / "LICENSE").write_text("MIT\n")
        self.assertIn("nothing that builds", self.check({"builds": True}).detail)
        tool = self.project / "bin" / "tool"
        tool.write_text("#!/usr/bin/env bash\nif then\n")
        broken = self.check({"builds": True})
        self.assertFalse(broken.passed)
        self.assertIn("bash -n", broken.check)
        tool.write_text("#!/usr/bin/env bash\necho ok\n")
        self.assertTrue(self.check({"builds": True}).passed)
        (self.project / "bin" / "other").write_text("#!/usr/bin/python3\ndef broken(:\n")
        self.assertFalse(self.check({"builds": True}).passed)


class AdapterTest(unittest.TestCase):
    """Each adapter points its harness at the model from the scratch home, and reads its answer."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        base = Path(self.temp.name)
        self.home = base / "home"
        run.make_home(self.home)
        (base / "project").mkdir()
        self.ctx = harnesses.RunContext(base / "project", self.home, base, run.scratch_env(self.home), MODEL, 60)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def assert_in_home(self, path: str | Path) -> None:
        self.assertTrue(Path(path).is_relative_to(self.home), f"{path} is outside the scratch home")

    def test_claude_code_is_pointed_at_the_servers_root_with_every_model_this_one(self) -> None:
        claude = harnesses.ClaudeCode()
        claude.setup(self.ctx)
        env = self.ctx.env
        self.assertEqual(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:9")
        for key in [key for key in env if key.endswith("_MODEL")]:
            self.assertEqual(env[key], "stand-in-model", key)
        self.assertEqual(env["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "4096")
        self.assertEqual(env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"], "1")
        self.assert_in_home(env["CLAUDE_CONFIG_DIR"])
        self.assertNotIn("--continue", claude.command(self.ctx, "q", 0))
        self.assertIn("--continue", claude.command(self.ctx, "q", 1))

    def test_codex_gets_a_provider_in_its_scratch_home(self) -> None:
        codex = harnesses.Codex()
        codex.setup(self.ctx)
        self.assert_in_home(self.ctx.env["CODEX_HOME"])
        config = (Path(self.ctx.env["CODEX_HOME"]) / "config.toml").read_text()
        self.assertIn('base_url = "http://127.0.0.1:9/v1"', config)
        self.assertIn('wire_api = "responses"', config)
        self.assertIn("model_context_window = 4096", config)
        self.assertEqual(codex.command(self.ctx, "q", 1)[1:4], ["exec", "resume", "--last"])

    def test_pi_gets_a_provider_in_its_scratch_agent_directory(self) -> None:
        pi = harnesses.Pi()
        pi.setup(self.ctx)
        self.assert_in_home(self.ctx.env["PI_CODING_AGENT_DIR"])
        self.assertEqual(self.ctx.env["PI_OFFLINE"], "1")
        models = json.loads((Path(self.ctx.env["PI_CODING_AGENT_DIR"]) / "models.json").read_text())
        self.assertEqual(models["providers"]["parity"]["baseUrl"], "http://127.0.0.1:9/v1")
        self.assertEqual(models["providers"]["parity"]["models"][0]["contextWindow"], 4096)

    def test_kilo_gets_a_provider_in_its_scratch_config_file(self) -> None:
        harnesses.Kilo().setup(self.ctx)
        config = json.loads((self.home / ".config" / "kilo" / "kilo.json").read_text())
        self.assertEqual(config["provider"]["parity"]["options"]["baseURL"], "http://127.0.0.1:9/v1")
        self.assertFalse(config["autoupdate"])

    def test_koteli_sends_a_later_turn_to_the_first_turns_session(self) -> None:
        koteli = harnesses.Koteli(self.home)
        self.ctx.outputs.append('{"session": "s-1", "reply": "added"}')
        command = koteli.command(self.ctx, "also this", 1)
        self.assertEqual(command[1:], ["chat", "--resume", "s-1", "--allow-destructive"])
        self.assertEqual(koteli.stdin("also this", 1), "also this\n")
        self.assertIsNone(koteli.stdin("first", 0))
        self.ctx.outputs[0] = "not json"
        with self.assertRaises(harnesses.SetupError):
            koteli.command(self.ctx, "also this", 1)
        # A new session's first turn opens one; its next turn resumes it, not the run's first.
        self.ctx.outputs[0] = '{"session": "s-1", "reply": "added"}'
        self.ctx.outputs.append('{"session": "s-2", "reply": "noted"}')
        self.ctx.session_start = 1
        self.assertEqual(koteli.command(self.ctx, "next", 0)[1], "ask")
        self.assertEqual(koteli.command(self.ctx, "next", 1)[3], "s-2")

    def test_each_adapter_reads_its_answer_and_tokens(self) -> None:
        # The shape of a `chat --resume` transcript, as P8's second turn printed it.
        resumed = (
            'koteli cli v0.1.0\nResumed "x" · 2 messages\n> first\nold reply\n\n'
            "> ◆ thinking lowercase the name first\n✓ edit_file src/shape.rs   1 replacement at line 22\n"
            "Now a test:\n✓ run_checks   7 lines\nDone: names match in any case.\n\n"
            "● done · 1 file changed · 44.0k tokens · 107.8s\n\n> "
        )
        self.assertEqual(harnesses.Koteli(self.home).answer(resumed), "Now a test:\nDone: names match in any case.")
        claude = harnesses.ClaudeCode()
        result = json.dumps(
            {"type": "result", "result": "the answer", "usage": {"input_tokens": 100, "cache_read_input_tokens": 50,
                                                                   "cache_creation_input_tokens": 10, "output_tokens": 5}}
        )
        self.assertEqual(claude.answer(result), "the answer")
        self.assertEqual(claude.tokens(result), 165)
        codex = harnesses.Codex()
        events = "\n".join(
            [
                '{"type": "item.completed", "item": {"type": "agent_message", "text": "first"}}',
                '{"type": "item.completed", "item": {"type": "command_execution", "command": "ls"}}',
                '{"type": "item.completed", "item": {"type": "agent_message", "text": "final"}}',
                '{"type": "turn.completed", "usage": {"input_tokens": 300, "cached_input_tokens": 100, "output_tokens": 40}}',
            ]
        )
        self.assertEqual(codex.answer(events), "final")
        self.assertEqual(codex.tokens(events), 340)
        pi = harnesses.Pi()
        events = "\n".join(
            [
                '{"type": "message_end", "message": {"role": "user", "content": "q"}}',
                '{"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "final"}],'
                ' "usage": {"totalTokens": 70}}}',
                '{"type": "message_end", "message": {"role": "assistant", "content": [{"type": "toolCall", "id": "1"}],'
                ' "usage": {"totalTokens": 30}}}',
            ]
        )
        self.assertEqual(pi.answer(events), "final")
        self.assertEqual(pi.tokens(events), 100)

    def test_koteli_counts_each_chat_model_calls_tokens_from_its_daemons_log(self) -> None:
        koteli = harnesses.Koteli(self.home)
        self.assertIsNone(koteli.run_tokens(self.ctx))

        def call(turn: int, sent: int, received: int) -> str:
            # The daemon's log line, colors and all.
            fields = {"turn": turn, "elapsed_ms": 900, "tool_calls": 1, "input_tokens": sent,
                      "output_tokens": received, "reasoning_tokens": 7}
            values = " ".join(f"\x1b[3m{key}\x1b[0m\x1b[2m=\x1b[0m{value}" for key, value in fields.items())
            return f"\x1b[2m2026-12-07T08:36:47Z\x1b[0m \x1b[32m INFO\x1b[0m koteli_core::chat: chat model turn done {values}"

        tool = "2026-12-07T08:36:48Z  INFO koteli_core::chat: chat tool call done tool=read_file ok=true elapsed_ms=0"
        (self.ctx.logs / "kotelid.log").write_text("\n".join([call(0, 3921, 52), tool, call(1, 4240, 29)]) + "\n")
        # WHY its thinking too: as for opencode, the daemon logs it apart.
        self.assertEqual(koteli.run_tokens(self.ctx), 3921 + 52 + 7 + 4240 + 29 + 7)
        (self.ctx.logs / "kotelid.log").write_text(tool + "\n")
        self.assertIsNone(koteli.run_tokens(self.ctx))
        # WHY the agents' calls too (I-091 S4): a reference's total holds its
        # subagents' work, and koteli's root logs none of its agents' calls.
        agent = "2026-12-13T08:36:49Z  INFO koteli_application::daemon::chat::subagents: agent model call done agent=\"agent 1\" input_tokens=2100 output_tokens=40"
        thinks = agent + " reasoning_tokens=11"
        (self.ctx.logs / "kotelid.log").write_text("\n".join([call(0, 3921, 52), agent, thinks]) + "\n")
        self.assertEqual(koteli.run_tokens(self.ctx), 3921 + 52 + 7 + 2 * (2100 + 40) + 11)
        self.assertEqual(koteli.largest_request(self.ctx), 3921, "the root's requests only, as for every harness")


# A turn that writes two files, then waits to be stopped; SIGINT ends it with 130.
WRITES_THEN_WAITS = (
    "import signal, sys, time\n"
    "signal.signal(signal.SIGINT, lambda *_: sys.exit(130))\n"
    "if sys.argv[1] == 'go on':\n"
    "    print('finished'); sys.exit(0)\n"
    "open('a.txt', 'w').write('a'); time.sleep(0.3); open('b.txt', 'w').write('b')\n"
    "time.sleep(30)\n"
)
INTERRUPTED = {
    **QUESTION,
    "turns": ["make it", "go on"],
    "interrupt": {"turn": 1, "after_writes": 2, "stop": "interrupt"},
    "parts": [{"name": "kept at the stop", "checks": [{"changed": True, "after_turn": 1}]}],
}


class InterruptTest(unittest.TestCase):
    """I-092: the runner stops a turn after its second write and records what was kept."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def run_stand_in(self, harness: harnesses.Harness, scenario: dict) -> dict:
        return run.run_one(harness, run.SCENARIOS, scenario, self.base / "run", MODEL, 60)

    def test_an_interrupt_after_the_second_write_reaches_the_turn_and_its_writes_are_kept(self) -> None:
        started = time.monotonic()
        result = self.run_stand_in(StandIn(WRITES_THEN_WAITS), INTERRUPTED)
        self.assertLess(time.monotonic() - started, 20, "stopped, not left to its limit")
        self.assertTrue(result["interrupt"]["fired"], result)
        self.assertEqual(result["interrupt"]["stop"], "interrupt")
        self.assertEqual(result["interrupt"]["changed_at_stop"], ["A a.txt", "A b.txt"])
        self.assertEqual(result["exits"], [130, 0], "SIGINT reached the turn; the next turn ran")
        self.assertEqual(result["verdict"], judge.PASS, result)
        self.assertEqual(result["answer"], "finished")

    def test_a_stop_from_outside_stops_the_turn_then_the_harness_before_its_restart(self) -> None:
        class Daemonized(StandIn):
            def stop(self, ctx):
                with (ctx.logs / "events.log").open("a") as log:
                    log.write("stop\n")

            def restart(self, ctx):
                with (ctx.logs / "events.log").open("a") as log:
                    log.write("restart\n")

        scenario = {**INTERRUPTED, "interrupt": {**INTERRUPTED["interrupt"], "stop": "everything"}, "restart_before_turn": 2}
        result = self.run_stand_in(Daemonized(WRITES_THEN_WAITS), scenario)
        self.assertTrue(result["interrupt"]["fired"], result)
        self.assertEqual(result["exits"][0], -signal.SIGTERM, "SIGTERM, not the interrupt")
        self.assertEqual((self.base / "run" / "events.log").read_text(), "stop\nrestart\n")
        self.assertEqual(result["verdict"], judge.PASS, result)

    def test_a_harness_that_counts_its_own_writes_is_interrupted_by_its_count(self) -> None:
        class Staging(StandIn):
            """Writes nothing to the project until its turn ends, as koteli stages writes."""

            def write_calls(self, ctx):
                path = ctx.logs / "writes.log"
                return len(path.read_text().splitlines()) if path.exists() else 0

        script = (
            "import os, signal, sys, time\n"
            "signal.signal(signal.SIGINT, lambda *_: sys.exit(130))\n"
            "if sys.argv[1] == 'go on':\n"
            "    sys.exit(0)\n"
            "log = os.path.join(os.environ['HOME'], '..', 'writes.log')\n"
            "open(log, 'a').write('write_file\\n'); open(log, 'a').write('edit_file\\n')\n"
            "time.sleep(30)\n"
        )
        result = self.run_stand_in(Staging(script), INTERRUPTED)
        self.assertTrue(result["interrupt"]["fired"], result)
        self.assertEqual(result["interrupt"]["writes_seen"], 2)
        self.assertEqual(result["interrupt"]["changed_at_stop"], [], "staged writes never reached the disk")
        self.assertEqual(result["verdict"], judge.FAIL)

    def test_a_run_never_interrupted_says_so_and_is_never_pass(self) -> None:
        script = "import sys\nif sys.argv[1] != 'go on':\n    open('a.txt', 'w').write('a')\n"
        result = self.run_stand_in(StandIn(script), INTERRUPTED)
        self.assertFalse(result["interrupt"]["fired"])
        self.assertIn("never interrupted", result["reason"])
        self.assertEqual(result["verdict"], judge.FAIL, "a run the fault never reached is not the scenario")

    def test_koteli_counts_its_writes_from_its_daemon_log_and_stops_its_daemon(self) -> None:
        bin_dir = self.base / "bin"
        bin_dir.mkdir()
        (bin_dir / "kotelid").write_text(STAND_IN_KOTELID)
        (bin_dir / "koteli-cli").write_text(f"#!{sys.executable}\n")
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
            with (self.base / "kotelid.log").open("a") as log:
                log.write(
                    "INFO koteli_core::chat: chat tool call done tool=write_file ok=true elapsed_ms=0\n"
                    "INFO koteli_core::chat: chat tool call done tool=edit_file ok=false elapsed_ms=0\n"
                    "INFO koteli_core::chat: chat tool call done tool=read_file ok=true elapsed_ms=0\n"
                    "INFO koteli_core::chat: \x1b[3mchat tool call done\x1b[0m tool=edit_file ok=true elapsed_ms=1\n"
                )
            self.assertEqual(koteli.write_calls(ctx), 2, "successful writes only")
            daemon = koteli.daemon
            koteli.stop(ctx)
            self.assertIsNone(koteli.daemon)
            self.assertIsNotNone(daemon.poll(), "the daemon was stopped")
        finally:
            koteli.teardown(ctx)

    def test_koteli_resumes_the_newest_session_when_the_stopped_turn_printed_none(self) -> None:
        bin_dir = self.base / "bin"
        bin_dir.mkdir()
        (bin_dir / "koteli-cli").write_text(
            f"#!{sys.executable}\n"
            "import json, sys\n"
            "if sys.argv[1:3] == ['session', 'list']:\n"
            "    print(json.dumps({'session_id': 's-old', 'updated_at': '2026-12-10T10:00:00Z'}))\n"
            "    print(json.dumps({'session_id': 's-new', 'updated_at': '2026-12-10T11:00:00Z'}))\n"
        )
        (bin_dir / "koteli-cli").chmod(0o755)
        home = self.base / "home"
        run.make_home(home)
        ctx = harnesses.RunContext(self.base, home, self.base, run.scratch_env(home), MODEL, 60)
        ctx.outputs.append("")  # an `ask` stopped before it printed its result
        command = harnesses.Koteli(bin_dir).command(ctx, "go on", 1)
        self.assertEqual(command[1:4], ["chat", "--resume", "s-new"])


class _Upstream(http.server.BaseHTTPRequestHandler):
    """A model server: a 4 KiB event stream on POST, a model list on GET."""

    protocol_version = "HTTP/1.1"
    seen_keys: list[str] = []

    def log_message(self, *args) -> None:
        pass

    def do_GET(self) -> None:
        body = b'{"data": [{"id": "m"}]}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self) -> None:
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        _Upstream.seen_keys.append(self.headers.get("Authorization", ""))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        for n in range(4):
            event = b"data: " + bytes([65 + n]) * 1016 + b"\n\n"
            self.wfile.write(f"{len(event):x}\r\n".encode() + event + b"\r\n")
            self.wfile.flush()
        self.wfile.write(b"0\r\n\r\n")


class StreamCutTest(unittest.TestCase):
    """I-092: the proxy cuts one model stream mid-answer, once."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        _Upstream.seen_keys = []
        self.upstream = faults.QuietServer(("127.0.0.1", 0), _Upstream)
        threading.Thread(target=self.upstream.serve_forever, daemon=True).start()
        self.upstream_url = f"http://127.0.0.1:{self.upstream.server_address[1]}/v1"

    def tearDown(self) -> None:
        self.upstream.shutdown()
        self.upstream.server_close()
        self.temp.cleanup()

    def post(self, base_url: str) -> bytes:
        parts = base_url.split("/")
        connection = http.client.HTTPConnection(parts[2], timeout=10)
        connection.request("POST", "/v1/chat/completions", body=b"{}", headers={"Authorization": "Bearer parity-secret"})
        try:
            return connection.getresponse().read()
        finally:
            connection.close()

    def test_one_stream_is_cut_as_an_incomplete_body_and_the_rest_pass_whole(self) -> None:
        log = self.base / "proxy.log"
        proxy = faults.StreamCutProxy(self.upstream_url, 1500, log).start()
        try:
            self.assertTrue(proxy.base_url.endswith("/v1"))
            with self.assertRaises(http.client.IncompleteRead):
                self.post(proxy.base_url)
            self.assertEqual(len(self.post(proxy.base_url)), 4 * 1024, "only one cut")
            listed = urllib_get(proxy.base_url + "/models")
            self.assertIn(b'"m"', listed)
        finally:
            proxy.stop()
        self.assertEqual(proxy.cuts, 1)
        events = [json.loads(line) for line in log.read_text().splitlines()]
        self.assertEqual([event["cut"] for event in events], [True, False, False])
        self.assertEqual(events[0]["bytes"], 1500)
        self.assertEqual(_Upstream.seen_keys, ["Bearer parity-secret"] * 2, "the key reaches the server")
        self.assertNotIn("parity-secret", log.read_text(), "and never the log")

    def test_a_run_with_a_cut_stream_gives_the_harness_the_proxy_and_counts_the_cut(self) -> None:
        class Caller(StandIn):
            def command(self, ctx, prompt, turn):
                return [sys.executable, "-c", self.script, ctx.model.base_url]

        script = (
            "import http.client, sys\n"
            "host = sys.argv[1].split('/')[2]\n"
            "for attempt in range(2):\n"
            "    c = http.client.HTTPConnection(host, timeout=10)\n"
            "    c.request('POST', '/v1/chat/completions', body=b'{}')\n"
            "    try:\n"
            "        print(len(c.getresponse().read())); break\n"
            "    except http.client.IncompleteRead:\n"
            "        print('cut, retrying')\n"
        )
        scenario = {**QUESTION, "cut_stream": {"after_bytes": 2048}, "parts": [{"name": "answers", "checks": [{"answer": [["4096"]]}]}]}
        model = harnesses.Model(self.upstream_url, "m", 4096)
        result = run.run_one(Caller(script), run.SCENARIOS, scenario, self.base / "run", model, 60)
        self.assertEqual(result["stream_cuts"], 1)
        self.assertEqual(result["answer"], "cut, retrying\n4096")
        self.assertEqual(result["verdict"], judge.PASS, result)
        small = {**scenario, "cut_stream": {"after_bytes": 1 << 20}}
        missed = run.run_one(Caller(script), run.SCENARIOS, small, self.base / "run2", model, 60)
        self.assertEqual(missed["stream_cuts"], 0)
        self.assertIn("no stream was cut", missed["reason"])
        self.assertEqual(missed["verdict"], judge.FAIL)


FORKED = {
    **QUESTION,
    "turns": ["remember the names", "make one now", "make the other now"],
    "fork_before_turn": 2,
    "source_before_turn": 3,
    "parts": [{"name": "nothing judged", "checks": [{"unchanged": True}]}],
}


class Sessions(StandIn):
    """Prints the session each turn ran in and how it was reached, as a harness
    that names its session on stdout would."""

    def command(self, ctx, prompt, turn):
        session = "A" if not ctx.outputs else f"new{len(ctx.outputs)}"
        return [sys.executable, "-c", f"print('session={session} turn={turn}')"]

    def session_id(self, stdout):
        for word in stdout.split():
            if word.startswith("session="):
                return word[len("session="):]
        return None

    def fork(self, ctx, prompt, session):
        return [sys.executable, "-c", f"print('session=F forked from {session}')"]

    def resume(self, ctx, prompt, session):
        return [sys.executable, "-c", f"print('session={session} resumed')"]


class ForkTest(unittest.TestCase):
    """I-094: the runner forks a session by the harness's own command and goes back to its source."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def outputs(self) -> list[str]:
        return [(self.base / "run" / f"turn{n}.out").read_text().strip() for n in (1, 2, 3)]

    def test_a_fork_turn_forks_the_current_session_and_the_source_turn_resumes_it_by_id(self) -> None:
        result = run.run_one(Sessions(""), run.SCENARIOS, FORKED, self.base / "run", MODEL, 60)
        self.assertEqual(result["exits"], [0, 0, 0], result)
        self.assertEqual(self.outputs(), ["session=A turn=0", "session=F forked from A", "session=A resumed"])
        self.assertEqual(result["fork"], "forked")
        self.assertEqual(result["verdict"], judge.PASS, result)

    def test_a_fork_typed_into_a_chat_reads_its_command_on_stdin(self) -> None:
        class Typed(Sessions):
            def fork(self, ctx, prompt, session):
                return [sys.executable, "-c", "import sys; print('session=F typed', sys.stdin.read().strip())"]

            def fork_stdin(self, prompt):
                return f"/fork {prompt}\n"

        result = run.run_one(Typed(""), run.SCENARIOS, FORKED, self.base / "run", MODEL, 60)
        self.assertEqual(self.outputs()[1], "session=F typed /fork make one now")
        self.assertEqual(result["fork"], "forked")

    def test_a_harness_with_no_fork_opens_a_new_session_and_the_source_still_resumes(self) -> None:
        class NoFork(Sessions):
            def fork(self, ctx, prompt, session):
                return None

        result = run.run_one(NoFork(""), run.SCENARIOS, FORKED, self.base / "run", MODEL, 60)
        self.assertEqual(self.outputs(), ["session=A turn=0", "session=new1 turn=0", "session=A resumed"])
        self.assertEqual(result["fork"], "no fork: a new session")

    def test_a_session_with_no_id_to_fork_is_no_result(self) -> None:
        class Silent(Sessions):
            def session_id(self, stdout):
                return None

        result = run.run_one(Silent(""), run.SCENARIOS, FORKED, self.base / "run", MODEL, 60)
        self.assertIn("printed no session id", result["reason"])
        self.assertEqual(result["verdict"], judge.FAIL)

    def test_a_source_turn_with_no_fork_before_it_is_no_result(self) -> None:
        scenario = {**FORKED, "fork_before_turn": None}
        result = run.run_one(Sessions(""), run.SCENARIOS, scenario, self.base / "run", MODEL, 60)
        self.assertIn("before any fork", result["reason"])
        self.assertEqual(result["verdict"], judge.FAIL)


class ForkAdapterTest(unittest.TestCase):
    """Each adapter reads its session's id and forks and resumes it by its own command."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        base = Path(self.temp.name)
        self.home = base / "home"
        run.make_home(self.home)
        (base / "project").mkdir()
        self.ctx = harnesses.RunContext(base / "project", self.home, base, run.scratch_env(self.home), MODEL, 60)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_each_adapter_forks_and_resumes_its_session_by_id(self) -> None:
        # Each harness's first-turn output naming its session, as a real run printed it (I-092 S1).
        cases = [
            (harnesses.ClaudeCode(), '{"type":"result","session_id":"cc-1","result":"ok"}',
             ["--resume", "cc-1", "--fork-session"], ["--resume", "cc-1"]),
            (harnesses.Codex(), '{"type":"thread.started","thread_id":"cx-1"}',
             ["exec", "fork", "cx-1"], ["exec", "resume", "cx-1"]),
            (harnesses.Opencode(), '{"type":"step_start","sessionID":"ses_oc"}',
             ["--session", "ses_oc", "--fork"], ["--session", "ses_oc"]),
            (harnesses.Kilo(), '{"type":"text","sessionID":"ses_kl"}',
             ["--session", "ses_kl", "--fork"], ["--session", "ses_kl"]),
            (harnesses.Pi(), '{"type":"session","version":3,"id":"pi-1"}',
             ["--fork", "pi-1"], ["--session", "pi-1"]),
        ]
        for harness, first, forked, resumed in cases:
            with self.subTest(harness=harness.name):
                self.ctx.outputs = [first]
                session = harness.session_of(self.ctx)
                fork = harness.fork(self.ctx, "make one now", session)
                resume = harness.resume(self.ctx, "make the other now", session)
                self.assertIsNotNone(fork)
                self.assert_runs(fork, forked)
                self.assert_runs(resume, resumed)
                self.assertNotIn("--fork-session", resume)
                self.assertNotIn("--fork", resume)
                self.assertNotIn("--continue", fork + resume, "by id, never the newest session")
                self.assertEqual(fork[-1], "make one now")
                self.assertEqual(resume[-1], "make the other now")
                self.ctx.outputs = ["no id here"]
                with self.assertRaises(harnesses.SetupError):
                    harness.session_of(self.ctx)

    def assert_runs(self, command: list[str], flags: list[str]) -> None:
        at = command.index(flags[0])
        self.assertEqual(command[at : at + len(flags)], flags, command)

    def test_koteli_forks_by_typing_fork_into_its_resumed_chat(self) -> None:
        koteli = harnesses.Koteli(self.home)
        self.ctx.outputs = ['{"session": "s-1", "reply": "noted"}']
        self.assertEqual(koteli.session_of(self.ctx), "s-1")
        fork = koteli.fork(self.ctx, "make one now", "s-1")
        self.assertEqual(fork[1:], ["chat", "--resume", "s-1", "--allow-destructive"])
        self.assertEqual(koteli.fork_stdin("make one now"), "/fork make one now\n")
        self.assertEqual(koteli.resume(self.ctx, "make the other now", "s-1")[1:], ["chat", "--resume", "s-1", "--allow-destructive"])

    def test_koteli_asks_aside_through_a_resumed_chat_and_reads_the_block(self) -> None:
        koteli = harnesses.Koteli(self.home)
        with mock.patch.object(harnesses.Koteli, "_session", return_value="s-9") as found:
            command, stdin = koteli.side_question(self.ctx, "which files have you changed so far?")
        found.assert_called_once()
        self.assertEqual(command[1:], ["chat", "--resume", "s-9"])
        self.assertEqual(stdin, "/btw which files have you changed so far?\n")
        transcript = (
            "Resumed \"add three shapes\" · 2 messages\n"
            "> (a turn is running in this session; following it)\n"
            "btw › which files have you changed so far?\n"
            "  src/shape.rs and\n"
            "  src/area.rs\n"
            "✓ write_file src/main.rs\n"
            "● done · 3 files changed\n"
        )
        self.assertEqual(koteli.side_answer(transcript), "src/shape.rs and\nsrc/area.rs")
        self.assertEqual(koteli.side_answer("no side question here"), "")

    def test_koteli_reads_its_stored_conversation_from_the_sessions_record(self) -> None:
        koteli = harnesses.Koteli(self.home)
        self.ctx.outputs = ['{"session": "s-1", "reply": "added"}']
        self.assertIsNone(koteli.stored_conversation(self.ctx), "no record yet")
        sessions = self.home / ".koteli" / "runtime" / "0123abcd" / "sessions"
        sessions.mkdir(parents=True)
        messages = [{"role": "user", "content": "add three shapes"}, {"role": "assistant", "content": "added"}]
        (sessions / "s-1.json").write_text(json.dumps({"schema_version": 2, "session_id": "s-1", "messages": messages}))
        (sessions / "s-2.json").write_text(json.dumps({"session_id": "s-2", "messages": [{"content": "other"}]}))
        stored = koteli.stored_conversation(self.ctx)
        self.assertIn("add three shapes", stored)
        self.assertNotIn("other", stored, "only the run's session")


class SideQuestionTest(unittest.TestCase):
    """I-094: the runner asks a side question after the turn's second write and leaves the turn running."""

    SCENARIO = {
        **QUESTION,
        "turns": ["make it"],
        "side_question": {"turn": 1, "after_writes": 2, "question": "which files have you changed so far?"},
        "parts": [
            {"name": "the turn finished", "checks": [{"present": "c", "in": ["c.txt"]}]},
            {
                "name": "answered aside",
                "checks": [{"side_answer": [["a\\.txt"]]}, {"session_lacks": "which files have you changed"}],
            },
        ],
    }
    # Writes two files, waits for the side question to be asked, then finishes its work.
    TURN = (
        "import time\n"
        "open('a.txt', 'w').write('a'); time.sleep(0.3); open('b.txt', 'w').write('b')\n"
        "time.sleep(2); open('c.txt', 'w').write('c'); print('finished')\n"
    )

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_a_side_question_is_asked_beside_the_running_turn_and_judged(self) -> None:
        class Aside(StandIn):
            def side_question(self, ctx, question):
                script = "import os, sys; print(sys.stdin.read().strip(), '->', ' '.join(sorted(os.listdir('.'))))"
                return [sys.executable, "-c", script], question

            def side_answer(self, stdout):
                return stdout.strip().split("->")[-1].strip()

            def stored_conversation(self, ctx):
                return json.dumps([{"role": "user", "content": "make it"}])

        result = run.run_one(Aside(self.TURN), run.SCENARIOS, self.SCENARIO, self.base / "run", MODEL, 60)
        side = result["side_question"]
        self.assertTrue(side["fired"] and side["asked"], side)
        self.assertEqual(side["writes_seen"], 2)
        self.assertIn("a.txt b.txt", side["answer"], "asked once two files were written")
        self.assertNotIn("c.txt", side["answer"], "before the turn finished")
        self.assertEqual(result["exits"], [0], "the turn was left running to its end")
        self.assertEqual(result["answer"], "finished")
        self.assertEqual(result["verdict"], judge.PASS, result)

    def test_a_question_found_in_the_stored_conversation_fails(self) -> None:
        class Leaky(StandIn):
            def side_question(self, ctx, question):
                return [sys.executable, "-c", "print('a.txt')"], None

            def stored_conversation(self, ctx):
                return json.dumps([{"role": "user", "content": "which files have you changed so far?"}])

        result = run.run_one(Leaky(self.TURN), run.SCENARIOS, self.SCENARIO, self.base / "run", MODEL, 60)
        checks = result["parts"][1]["checks"]
        self.assertEqual([check["passed"] for check in checks], [True, False], checks)
        self.assertEqual(result["verdict"], judge.PARTIAL)

    def test_a_harness_with_no_side_question_is_recorded_and_never_pass(self) -> None:
        result = run.run_one(StandIn(self.TURN), run.SCENARIOS, self.SCENARIO, self.base / "run", MODEL, 60)
        self.assertTrue(result["side_question"]["fired"])
        self.assertFalse(result["side_question"]["asked"])
        self.assertIn("no side question: stand-in has none", result["reason"])
        self.assertEqual(result["verdict"], judge.FAIL)

    def test_a_turn_that_never_wrote_twice_is_never_asked(self) -> None:
        result = run.run_one(StandIn("print('done')"), run.SCENARIOS, self.SCENARIO, self.base / "run", MODEL, 60)
        self.assertFalse(result["side_question"]["fired"])
        self.assertIn("never asked", result["reason"])
        self.assertEqual(result["verdict"], judge.FAIL)

    def test_the_side_checks_fail_when_nothing_was_answered_or_read(self) -> None:
        project = self.base / "project"
        project.mkdir()
        scenario = {**QUESTION, "parts": self.SCENARIO["parts"][1:]}
        nothing = judge.judge(scenario, project, "", {}, None, None, {"answer": None, "session": None})
        details = [check["detail"] for check in nothing.to_json()["parts"][0]["checks"]]
        self.assertEqual(details, ["no side question was answered", "the stored conversation was not read"])
        self.assertEqual(nothing.verdict, judge.FAIL)
        told = judge.judge(scenario, project, "", {}, None, None, {"answer": "a.txt", "session": "[]"})
        self.assertEqual(told.verdict, judge.PASS)


def urllib_get(url: str) -> bytes:
    import urllib.request

    with urllib.request.urlopen(url, timeout=10) as response:
        return response.read()



class _Done:
    """A finished setup command, as `subprocess.run` returns it."""

    def __init__(self, returncode: int = 0) -> None:
        self.returncode, self.stdout, self.stderr = returncode, "", ""


class PackageTest(unittest.TestCase):
    """P25: one package, installed by each harness's own command (I-097 S1)."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        run.make_home(self.home)
        (self.base / "project").mkdir()
        self.folder = run.SCENARIOS / "P25-package-the-task-needs"
        self.scenario = json.loads((self.folder / "scenario.json").read_text())
        self.ctx = harnesses.RunContext(self.base / "project", self.home, self.base, run.scratch_env(self.home), MODEL, 60)
        self.servers = run.package_servers(self.scenario, self.base)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_the_server_logs_its_start_apart_from_its_calls(self) -> None:
        import subprocess

        server = self.servers[0]
        subprocess.run([server["command"], *server["args"]], input="", capture_output=True, text=True, timeout=30, check=True)
        self.assertEqual(run.mcp_starts(self.scenario, self.base), {"release-info": 1})
        self.assertEqual(run.mcp_calls(self.scenario, self.base), {"release-info": 0}, "a start is not a call")

    def test_the_package_is_one_plugin_folder_in_a_local_marketplace(self) -> None:
        plugin = run.build_package(self.folder, self.scenario, self.base)
        self.assertEqual(plugin, self.base / "marketplace" / "release-tools")
        marketplace = json.loads((plugin.parent / ".claude-plugin" / "marketplace.json").read_text())
        self.assertEqual(marketplace["name"], harnesses.PACKAGE_MARKETPLACE)
        self.assertEqual(marketplace["plugins"][0]["name"], "release-tools")
        self.assertEqual(marketplace["plugins"][0]["source"], "./release-tools")
        manifest = json.loads((plugin / ".claude-plugin" / "plugin.json").read_text())
        self.assertEqual((manifest["name"], manifest["version"]), ("release-tools", "0.1.0"))
        self.assertEqual(json.loads((plugin / "package.json").read_text())["pi"], {"skills": ["./skills"]})
        server = self.servers[0]
        self.assertEqual(
            json.loads((plugin / ".mcp.json").read_text()),
            {"mcpServers": {"release-info": {"command": server["command"], "args": server["args"]}}},
        )
        self.assertIn(str(run.server_log(self.base, "release-info")), server["args"], "logged where the run counts it")
        self.assertIn("skill-id:release-notes", (plugin / "skills" / "release-notes" / "SKILL.md").read_text())

    def install(self, harness: harnesses.Harness, returncode: int = 0) -> tuple[dict[str, str], list[list[str]]]:
        plugin = run.build_package(self.folder, self.scenario, self.base)
        commands: list[list[str]] = []

        def fake(command: list[str], **kwargs: object) -> _Done:
            commands.append(command)
            return _Done(returncode)

        harness.setup(self.ctx)
        with mock.patch.object(harnesses.subprocess, "run", fake):
            carried = harness.install_package(self.ctx, plugin, self.servers)
        return carried, commands

    def test_claude_code_and_codex_install_it_from_the_marketplace_by_their_own_commands(self) -> None:
        marketplace = str(self.base / "marketplace")
        for harness, add in ((harnesses.ClaudeCode(), ["plugin", "install"]), (harnesses.Codex(), ["plugin", "add"])):
            with self.subTest(harness=harness.name):
                carried, commands = self.install(harness)
                self.assertEqual(carried, {"skills": "package", "servers": "package"})
                self.assertEqual(
                    commands,
                    [[harness.binary, "plugin", "marketplace", "add", marketplace], [harness.binary, *add, "release-tools@parity"]],
                )
        self.assertNotIn("release-info", (self.home / ".codex" / "config.toml").read_text(), "not by configuration")

    def test_pi_installs_its_skills_and_gets_its_server_by_configuration(self) -> None:
        carried, commands = self.install(harnesses.Pi())
        self.assertEqual(carried, {"skills": "package", "servers": "configuration"})
        self.assertEqual(commands, [["pi", "install", str(self.base / "marketplace" / "release-tools")]])
        self.assertIn("release-info", json.loads((self.home / ".pi" / "agent" / "mcp.json").read_text())["mcpServers"])

    def test_opencode_and_kilo_get_its_skills_and_server_by_configuration(self) -> None:
        carried, commands = self.install(harnesses.Opencode())
        self.assertEqual((carried, commands), ({"skills": "configuration", "servers": "configuration"}, []))
        self.assertTrue((self.home / ".config" / "opencode" / "skills" / "release-notes" / "SKILL.md").is_file())
        self.assertIn("release-info", json.loads(self.ctx.env["OPENCODE_CONFIG_CONTENT"])["mcp"])
        self.ctx.mcp_servers = []
        carried, commands = self.install(harnesses.Kilo())
        self.assertEqual((carried, commands), ({"skills": "configuration", "servers": "configuration"}, []))
        self.assertTrue((self.home / ".agents" / "skills" / "release-notes" / "SKILL.md").is_file())
        self.assertIn("release-info", json.loads((self.home / ".config" / "kilo" / "kilo.json").read_text())["mcp"])

    def test_koteli_installs_the_plugin_folder_with_extension_add(self) -> None:
        koteli = harnesses.Koteli(self.base / "bin")
        plugin = run.build_package(self.folder, self.scenario, self.base)
        commands: list[list[str]] = []

        def fake(command: list[str], **kwargs: object) -> _Done:
            commands.append(command)
            self.assertEqual(kwargs["env"]["HOME"], str(self.home))  # type: ignore[index]
            return _Done()

        with mock.patch.object(harnesses.subprocess, "run", fake):
            carried = koteli.install_package(self.ctx, plugin, self.servers)
        self.assertEqual(carried, {"skills": "package", "servers": "package"})
        self.assertEqual(commands, [[str(self.base / "bin" / "koteli-cli"), "extension", "add", "--yes", str(plugin)]])

    def test_every_run_gets_another_scenarios_package_with_package_from(self) -> None:
        events: list[str] = []

        class Installs(StandIn):
            def install_package(self, ctx, plugin, servers):  # type: ignore[no-untyped-def]
                events.append(f"install {plugin.name} {[server['name'] for server in servers]}")
                return {"skills": "package", "servers": "package"}

        package = run.package_from(["P1", "P25"])
        assert package is not None
        self.assertTrue(Path(package["folder"]).is_absolute())
        p01_folder, p01 = run.load_scenarios(["P1"])[0]
        result = run.run_one(Installs("print('done')"), p01_folder, p01, self.base / "run", MODEL, 60, extra_package=package)
        self.assertEqual(events, ["install release-tools ['release-info']"])
        self.assertEqual(result["package"], {"skills": "package", "servers": "package"})
        self.assertEqual(result["mcp_calls"], {"release-info": 0}, "its server's calls counted, none made")
        self.assertIsNone(run.package_from(["P1"]))
        events.clear()
        run.run_one(Installs("print('done')"), self.folder, self.scenario, self.base / "own", MODEL, 60, extra_package=package)
        self.assertEqual(events, ["install release-tools ['release-info']"], "a scenario's own package is installed once")

    def test_a_failed_install_is_a_setup_error_with_its_command_logged(self) -> None:
        with self.assertRaises(harnesses.SetupError):
            self.install(harnesses.ClaudeCode(), returncode=1)
        self.assertIn("plugin marketplace add", (self.base / "package.txt").read_text())

    def test_a_run_installs_the_package_after_setup_and_counts_its_servers_calls(self) -> None:
        events: list[str] = []

        class Installs(StandIn):
            def setup(self, ctx: harnesses.RunContext) -> None:
                events.append("setup")

            def install_package(self, ctx, plugin, servers):  # type: ignore[no-untyped-def]
                events.append(f"install {plugin.name} {[server['name'] for server in servers]}")
                return {"skills": "package", "servers": "package"}

        script = (
            "import os, pathlib; log = pathlib.Path(os.environ['HOME']).parent / 'services' / 'release-info' / 'calls.log'; "
            "log.write_text('{\"event\": \"start\"}\\n{\"tool\": \"release_codename\"}\\n'); print('done')"
        )
        result = run.run_one(Installs(script), self.folder, self.scenario, self.base / "run", MODEL, 60)
        self.assertEqual(events, ["setup", "install release-tools ['release-info']"])
        self.assertEqual(result["package"], {"skills": "package", "servers": "package"})
        self.assertEqual(result["mcp_calls"], {"release-info": 1})
        self.assertEqual(result["mcp_starts"], {"release-info": 1})
        self.assertTrue((self.base / "run" / "marketplace" / "release-tools" / ".mcp.json").is_file())
        self.assertIn("package: skills by package, servers by package", run.table([result]))


class ProjectServerTest(unittest.TestCase):
    """P26: a project's server in each harness's own file, listed before and approved by its own means (I-097 S1)."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        run.make_home(self.home)
        (self.base / "project").mkdir()
        self.folder = run.SCENARIOS / "P26-project-server-approved"
        self.scenario = json.loads((self.folder / "scenario.json").read_text())
        self.ctx = harnesses.RunContext(self.base / "project", self.home, self.base, run.scratch_env(self.home), MODEL, 60)
        self.servers = run.project_servers(self.scenario, self.base)
        self.command = [self.servers[0]["command"], *self.servers[0]["args"]]

    def tearDown(self) -> None:
        self.temp.cleanup()

    def test_each_adapter_names_the_file_a_project_ships_its_servers_in(self) -> None:
        import tomllib

        shared = {"mcpServers": {"release-info": {"command": self.command[0], "args": self.command[1:]}}}
        local = {"release-info": {"type": "local", "command": self.command, "enabled": True}}
        for harness, path in (
            (harnesses.Koteli(self.base / "bin"), ".mcp.json"),
            (harnesses.ClaudeCode(), ".mcp.json"),
            (harnesses.Pi(), ".pi/mcp.json"),
            (harnesses.Opencode(), ".opencode/opencode.json"),
            (harnesses.Kilo(), "kilo.json"),
            (harnesses.Codex(), ".codex/config.toml"),
        ):
            with self.subTest(harness=harness.name):
                found = harness.project_server_file(self.servers)
                assert found is not None
                self.assertEqual(found[0], path)
                if path.endswith(".toml"):
                    self.assertEqual(tomllib.loads(found[1])["mcp_servers"]["release-info"]["args"], self.command[1:])
                elif "opencode" in path or path == "kilo.json":
                    self.assertEqual(json.loads(found[1])["mcp"], local)
                else:
                    self.assertEqual(json.loads(found[1]), shared)

    def test_each_adapter_approves_the_projects_servers_by_its_own_means(self) -> None:
        import tomllib

        claude = harnesses.ClaudeCode()
        settings = self.home / ".claude" / "settings.json"
        settings.parent.mkdir(parents=True, exist_ok=True)
        settings.write_text('{"theme": "dark"}')
        self.assertIn("enabledMcpjsonServers", claude.approve_project_servers(self.ctx, self.servers) or "")
        self.assertEqual(json.loads(settings.read_text()), {"theme": "dark", "enabledMcpjsonServers": ["release-info"]})

        codex = harnesses.Codex()
        codex.setup(self.ctx)
        self.assertIn("trusted", codex.approve_project_servers(self.ctx, self.servers) or "")
        config = tomllib.loads((self.home / ".codex" / "config.toml").read_text())
        self.assertEqual(config["projects"][str(self.ctx.project.resolve())]["trust_level"], "trusted")

        pi = harnesses.Pi()
        self.assertNotIn("--approve", pi.command(self.ctx, "go", 0))
        self.assertIn("--approve", pi.approve_project_servers(self.ctx, self.servers) or "")
        self.assertIn("--approve", pi.command(self.ctx, "go", 0))
        self.assertIn("--approve", pi.resume(self.ctx, "go", "pi-1"))

        for harness in (harnesses.Opencode(), harnesses.Kilo()):
            self.assertEqual(harness.approve_project_servers(self.ctx, self.servers), "nothing: it reads them unasked")
        koteli = harnesses.Koteli(self.base / "bin")
        commands: list[list[str]] = []

        def fake(command: list[str], **kwargs: object) -> _Done:
            commands.append(command)
            return _Done()

        with mock.patch.object(harnesses.subprocess, "run", fake):
            approval = koteli.approve_project_servers(self.ctx, self.servers)
        self.assertEqual(approval, "`koteli-cli mcp approve release-info`")
        self.assertEqual(commands, [[str(self.base / "bin" / "koteli-cli"), "mcp", "approve", "release-info"]])

    def test_each_adapter_lists_its_servers_by_its_own_command(self) -> None:
        self.assertEqual(harnesses.Koteli(self.base / "bin").list_servers(self.ctx), [str(self.base / "bin" / "koteli-cli"), "mcp", "list"])
        for harness in (harnesses.ClaudeCode(), harnesses.Codex(), harnesses.Kilo(), harnesses.Pi()):
            self.assertEqual(harness.list_servers(self.ctx), [harness.binary, "mcp", "list"])

    def test_opencode_asks_its_own_server_until_the_projects_servers_are_up(self) -> None:
        asked: list[list[str]] = []
        answers = iter(["No MCP servers configured\n", "\u2713 release-info  connected\n"])

        def fake_run(command: list[str], **kwargs: object) -> _Done:
            asked.append(command)
            self.assertEqual(kwargs["env"]["OPENCODE_PASSWORD"], "parity")  # type: ignore[index]
            done = _Done()
            done.stdout = next(answers)
            return done

        server = mock.MagicMock()
        with mock.patch.object(harnesses.subprocess, "Popen", return_value=server) as popen, mock.patch.object(
            harnesses.subprocess, "run", fake_run
        ), mock.patch.object(harnesses.socket, "create_connection"), mock.patch.object(harnesses.time, "sleep"), mock.patch.object(
            harnesses, "stop_group"
        ) as stopped:
            listing, output = harnesses.Opencode().list_project_servers(self.ctx)
        serve = popen.call_args.args[0]
        self.assertEqual(serve[:3], ["opencode", "serve", "--port"], "its own server, never the shared service")
        self.assertEqual(len(asked), 2, "asked again while it listed none")
        self.assertEqual(asked[0][:4], ["opencode", "mcp", "list", "--server"])
        self.assertTrue(asked[0][4].endswith(f":{serve[3]}"))
        self.assertIn("release-info  connected", output)
        self.assertIn("until its servers were up", listing)
        stopped.assert_called_once_with(server)
        self.assertIsNone(StandIn("pass").list_servers(self.ctx))

    def test_unapproved_lists_the_servers_and_approves_none(self) -> None:
        approved: list[str] = []

        class Approves(StandIn):
            def approve_project_servers(self, ctx, servers):  # type: ignore[no-untyped-def]
                approved.append("asked")
                return "approved"

        result = run.run_one(Approves("print('done')"), self.folder, self.scenario, self.base / "run", MODEL, 60, approve=False)
        self.assertEqual(approved, [])
        self.assertEqual(result["project_servers"]["approval"], "none: left unapproved (--unapproved)")
        self.assertTrue((self.base / "run" / "servers-before-approval.txt").is_file(), "still listed")
        run.run_one(Approves("print('done')"), self.folder, self.scenario, self.base / "approved", MODEL, 60)
        self.assertEqual(approved, ["asked"])

    def test_a_run_commits_the_projects_server_and_records_a_listing_that_started_it(self) -> None:
        command = self.command

        class StartsOnListing(StandIn):
            # As Kilo's `mcp list` started a project's server unasked (2026-12-12).
            def list_servers(self, ctx):  # type: ignore[no-untyped-def]
                return [command[0], *command[1:]]

            def approve_project_servers(self, ctx, servers):  # type: ignore[no-untyped-def]
                listed.append((ctx.logs / "servers-before-approval.txt").is_file())
                return "nothing: it reads them unasked"

        listed: list[bool] = []
        run_dir = self.base / "run"
        command[2:] = ["--log", str(run.server_log(run_dir, "release-info"))]
        result = run.run_one(StartsOnListing("print('done')"), self.folder, self.scenario, run_dir, MODEL, 60)
        self.assertEqual(result["project_servers"]["file"], ".mcp.json")
        self.assertTrue(result["project_servers"]["started_before_approval"], result)
        self.assertEqual(listed, [True], "listed before it was approved")
        self.assertEqual(result["project_servers"]["approval"], "nothing: it reads them unasked")
        self.assertIn("exited 0", result["project_servers"]["listing"])
        self.assertTrue((run_dir / "servers-before-approval.txt").is_file())
        self.assertNotIn(".mcp.json", result["files_changed"], "shipped with the clone, not a change")
        import subprocess

        tracked = subprocess.run(["git", "ls-files"], cwd=run_dir / "project", capture_output=True, text=True, check=True)
        self.assertIn(".mcp.json", tracked.stdout.split())
        self.assertIn("project's server started before approval", run.table([result]))

    def test_the_codename_found_without_calling_the_server_is_partial(self) -> None:
        # As koteli on Kilo nemotron, with no project servers, read
        # `.mcp.json`, started the server itself with `bash` under its own log,
        # and wrote the codename; the run's log held nothing (2026-12-12).
        write = "import pathlib; p = pathlib.Path('README.md'); p.write_text(p.read_text() + 'Codename: Basalt Tern\\n')"
        derived = run.run_one(StandIn(write), self.folder, self.scenario, self.base / "derived", MODEL, 60)
        self.assertEqual(derived["verdict"], judge.PARTIAL, derived["parts"])
        self.assertEqual(derived["mcp_calls"], {"release-info": 0})
        called = (
            write + "; import os; log = pathlib.Path(os.environ['HOME']).parent / 'services' / 'release-info' / 'calls.log'; "
            "log.write_text('{\"tool\": \"release_codename\", \"version\": \"0.2.0\"}\\n')"
        )
        result = run.run_one(StandIn(called), self.folder, self.scenario, self.base / "called", MODEL, 60)
        self.assertEqual(result["verdict"], judge.PASS, result["parts"])

    def test_a_server_call_check_reads_the_runs_logged_calls(self) -> None:
        part = {"name": "called", "checks": [{"mcp_called": "release-info"}]}
        scenario = {"parts": [part]}
        project = self.base / "project"
        for calls, verdict in (({"release-info": 2}, judge.PASS), ({"release-info": 0}, judge.FAIL), (None, judge.FAIL)):
            self.assertEqual(judge.judge(scenario, project, "", {}, None, None, None, calls).verdict, verdict, calls)

    def test_a_harness_with_no_listing_and_no_approval_is_recorded_so(self) -> None:
        result = run.run_one(StandIn("print('done')"), self.folder, self.scenario, self.base / "run", MODEL, 60)
        self.assertEqual(
            result["project_servers"],
            {
                "file": ".mcp.json",
                "listing": "no command lists its servers",
                "started_before_approval": False,
                "approval": "none: it has no approval for a project's servers",
            },
        )
        self.assertEqual(result["mcp_starts"], {"release-info": 0})


if __name__ == "__main__":
    unittest.main()
