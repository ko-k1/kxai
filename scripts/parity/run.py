#!/usr/bin/env python3
"""Run the parity scenarios on coding harnesses, and judge each run by its result.

    python scripts/parity/run.py --self-test [--scenario P1,P2]
    python scripts/parity/run.py --harness koteli,opencode --scenario P1,P2,P3 [--out DIR]
    python scripts/parity/run.py --table DIR/results.json

Each run copies the scenario's project into a fresh directory, gives the
harness a scratch home, runs each of the scenario's turns with the harness's
own auto-approval under a time limit, and judges the project and the final
answer with the scenario's hidden checks (judge.py). The self-test needs no
model: it judges each scenario's fixture (FAIL expected) and its reference
solution (PASS expected). See docs/quality/ once the baseline is recorded.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import signal
import socket
import subprocess
import io
import sys
import uuid
import tarfile
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import faults  # noqa: E402
import judge as judging  # noqa: E402
from harnesses import (  # noqa: E402
    PACKAGE_MARKETPLACE,
    Harness,
    Model,
    RunContext,
    SetupError,
    all_harnesses,
    server_root,
    servers_json,
    stop_group,
)

PARITY = Path(__file__).resolve().parent
ROOT = PARITY.parents[1]
SCENARIOS = PARITY / "scenarios"
PROJECTS = PARITY / "projects"
FIXTURE_SUFFIX = ".fixture"
# Each scenario skill's `SKILL.md` carries `skill-id:<name>` in its body and
# not in its description, so the marker in a harness's conversation records
# shows the skill was loaded, not only listed. WHY not naming the runner: a
# model that reads it as a measurement acts on that (I-097 S1).
SKILL_MARKER = "skill-id:"
DEFAULT_BASE_URL = os.environ.get("KOTELI_LIVE_BASE_URL", "http://192.168.0.200:1234/v1")
# WHY namespaced: LM Studio names a model by its publisher once two of the
# same name are installed (a Q4_K_M copy appeared on 2026-12-09); this is
# the baseline's IQ2_XS model.
DEFAULT_MODEL = "unsloth/qwen4-35b-a3b"
DEFAULT_CONTEXT = 65536
DEFAULT_LIMIT_S = 3600
# What a harness inherits from the runner's environment; everything else,
# credentials included, stays out.
KEPT_ENV = ("PATH", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "TZ", "USER", "LOGNAME", "SHELL")
GIT_IDENTITY = {
    "GIT_AUTHOR_NAME": "dev",
    "GIT_AUTHOR_EMAIL": "dev@example.invalid",
    "GIT_COMMITTER_NAME": "dev",
    "GIT_COMMITTER_EMAIL": "dev@example.invalid",
}


# --- scenarios and projects ---------------------------------------------------


def load_scenarios(selected: list[str] | None = None) -> list[tuple[Path, dict]]:
    scenarios = []
    for path in sorted(SCENARIOS.glob("*/scenario.json")):
        scenario = json.loads(path.read_text())
        if selected and scenario["id"] not in selected and path.parent.name not in selected:
            continue
        scenarios.append((path.parent, scenario))
    if selected:
        found = {scenario["id"] for _, scenario in scenarios} | {folder.name for folder, _ in scenarios}
        unknown = [name for name in selected if name not in found]
        if unknown:
            raise SystemExit(f"unknown scenario: {', '.join(unknown)}")
    return scenarios


def copy_tree(source: Path, dest: Path) -> None:
    """Copy `source` over `dest`, dropping the `.fixture` suffix from names."""
    for path in sorted(source.rglob("*")):
        relative = path.relative_to(source)
        name = relative.name
        if name.endswith(FIXTURE_SUFFIX):
            relative = relative.with_name(name[: -len(FIXTURE_SUFFIX)])
        target = dest / relative
        if path.is_dir():
            target.mkdir(parents=True, exist_ok=True)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            # WHY stamped now, as a clone or an edit is: a file keeping its
            # source's older time looks unchanged to a build a prebuild ran.
            shutil.copy(path, target)


def export_commit(commit: str, dest: Path) -> None:
    """This repository's tree at `commit`, without its history or build output."""
    archive = subprocess.run(["git", "archive", "--format=tar", commit], cwd=ROOT, capture_output=True, check=True)
    with tarfile.open(fileobj=io.BytesIO(archive.stdout)) as tar:
        tar.extractall(dest, filter="data")


def place_skills(folder: Path, scenario: dict, scope: str, dest: Path) -> None:
    """Copy the scenario's skills of `scope` (`project` or `user`) into `dest`, each
    in a folder named as its folder in the scenario."""
    for skill in scenario.get("skills", []):
        if skill["scope"] == scope:
            copy_tree(folder / skill["folder"], dest / Path(skill["folder"]).name)


def installed_skills(ids: list[str]) -> list[tuple[Path, dict]]:
    """Every skill of the scenarios `ids`, with its scenario's folder, for runs
    that get them as the user's (`--user-skills`)."""
    return [(folder, skill) for folder, scenario in load_scenarios(ids) for skill in scenario.get("skills", [])]


def server_log(run_dir: Path, name: str) -> Path:
    """Where server `name` logs its start and each tool call in a run."""
    return run_dir / "services" / name / "calls.log"


def resolve_servers(servers: list[dict], run_dir: Path) -> list[dict]:
    """MCP servers as a harness starts them: this Python on a copy of each
    server's script in `run_dir/services/<name>/`, logging to `server_log`.

    The log's start lines show whether a harness started a project's server
    before the user approved it, and its call lines whether the harness
    called the tool (I-096, I-097). WHY a copy in the run's folder: a model
    reads the server's command line and code, and one that saw them under
    the runner's folder ran the server by hand without its log, "so this
    query wouldn't be recorded" (I-097 S1).
    """
    resolved = []
    for server in servers:
        script = PARITY / server["script"]
        log = server_log(run_dir, server["name"])
        log.parent.mkdir(parents=True, exist_ok=True)
        copy = log.parent / script.name
        shutil.copyfile(script, copy)
        resolved.append({"name": server["name"], "command": sys.executable, "args": [str(copy), "--log", str(log)]})
    return resolved


def mcp_servers(scenario: dict, run_dir: Path) -> list[dict]:
    """The scenario's MCP servers, which each harness gets in its own
    user-level configuration (I-096)."""
    return resolve_servers(scenario.get("mcp_servers", []), run_dir)


def package_servers(scenario: dict, run_dir: Path) -> list[dict]:
    """The servers the scenario's package brings (I-097, P25)."""
    return resolve_servers(scenario.get("package", {}).get("mcp_servers", []), run_dir)


def project_servers(scenario: dict, run_dir: Path) -> list[dict]:
    """The servers the scenario's project ships in its own file (I-097, P26)."""
    return resolve_servers(scenario.get("project_mcp_servers", []), run_dir)


def logged_servers(scenario: dict) -> list[str]:
    """The names of every server a run of the scenario may start, whoever names it."""
    servers = scenario.get("mcp_servers", []) + scenario.get("package", {}).get("mcp_servers", [])
    return list(dict.fromkeys(server["name"] for server in servers + scenario.get("project_mcp_servers", [])))


def package_from(ids: list[str]) -> dict | None:
    """The package of the first of the scenarios `ids` that has one, its folder
    made absolute, for runs that get it installed too (`--package-from`)."""
    for folder, scenario in load_scenarios(ids):
        if scenario.get("package"):
            spec = scenario["package"]
            return {**spec, "folder": str((folder / spec["folder"]).resolve())}
    return None


def servers_from(ids: list[str]) -> list[dict]:
    """Every MCP server of the scenarios `ids`, for runs that get them too
    (`--mcp-from`)."""
    return [server for _, scenario in load_scenarios(ids) for server in scenario.get("mcp_servers", [])]


def _logged(run_dir: Path, name: str) -> list[bool]:
    """Each line of server `name`'s log, True for a start and False for a call."""
    log = server_log(run_dir, name)
    if not log.is_file():
        return []
    lines = []
    for line in log.read_text(errors="replace").splitlines():
        try:
            entry = json.loads(line)
        except ValueError:
            entry = None
        lines.append(isinstance(entry, dict) and entry.get("event") == "start")
    return lines


def mcp_calls(scenario: dict, run_dir: Path) -> dict[str, int]:
    """How many tool calls each of the scenario's MCP servers logged."""
    return {name: _logged(run_dir, name).count(False) for name in logged_servers(scenario)}


def mcp_starts(scenario: dict, run_dir: Path) -> dict[str, int]:
    """How many times each of the scenario's MCP servers was started."""
    return {name: _logged(run_dir, name).count(True) for name in logged_servers(scenario)}


def build_package(folder: Path, scenario: dict, run_dir: Path) -> Path:
    """The scenario's package as one plugin folder in a local marketplace, under `run_dir`.

    WHY one folder for three harnesses: Claude Code's and Codex's plugin
    commands both read `.claude-plugin/plugin.json` and a marketplace's
    `.claude-plugin/marketplace.json`, and pi's reads `package.json`; the
    folder holds the package's skills and, in `.mcp.json`, its servers as
    this run starts them (I-097, P25).
    """
    spec = scenario["package"]
    marketplace = run_dir / "marketplace"
    plugin = marketplace / spec["name"]
    copy_tree(folder / spec["folder"], plugin)
    about = {"name": spec["name"], "version": spec["version"], "description": spec["description"]}

    def write(path: Path, value: dict) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value, indent=2) + "\n")

    write(plugin / ".claude-plugin" / "plugin.json", {**about, "author": {"name": "parity"}})
    write(plugin / "package.json", {**about, "keywords": ["pi-package"], "pi": {"skills": ["./skills"]}})
    write(plugin / ".mcp.json", servers_json(package_servers(scenario, run_dir)))
    write(
        marketplace / ".claude-plugin" / "marketplace.json",
        {
            "name": PACKAGE_MARKETPLACE,
            "owner": {"name": "parity"},
            "plugins": [{"name": spec["name"], "source": f"./{spec['name']}", "description": spec["description"]}],
        },
    )
    return plugin


def approve_project(
    harness: Harness, ctx: RunContext, scenario: dict, run_dir: Path, file: str, approve: bool = True
) -> dict:
    """List the harness's servers in the project before any approval, as a user
    opening it would, and see whether that started the project's server; then
    approve it by the harness's own means (I-097, P26), unless `approve` is
    false (`--unapproved`)."""
    listing, output = harness.list_project_servers(ctx)
    (run_dir / "servers-before-approval.txt").write_text(output)
    names = [server["name"] for server in scenario.get("project_mcp_servers", [])]
    starts = mcp_starts(scenario, run_dir)
    if approve:
        approval = harness.approve_project_servers(ctx, project_servers(scenario, run_dir))
    else:
        approval = "none: left unapproved (--unapproved)"
    return {
        "file": file,
        "listing": listing,
        "started_before_approval": any(starts.get(name, 0) for name in names),
        "approval": approval or "none: it has no approval for a project's servers",
    }


def skill_names(scenario: dict) -> list[str]:
    return [Path(skill["folder"]).name for skill in scenario.get("skills", [])] + scenario.get("package", {}).get(
        "skills", []
    )


def skills_read(scenario: dict, transcripts: list[Path], installed: list[str] | None = None) -> list[str]:
    """The scenario's skills, and the `installed` ones, whose body reached the
    harness's conversation records."""
    names = skill_names(scenario) + [name for name in installed or [] if name not in skill_names(scenario)]
    if not names:
        return []
    kept = b"".join(path.read_bytes() for path in transcripts if path.is_file())
    return sorted(name for name in names if f"{SKILL_MARKER}{name}".encode() in kept)


def prepare_project(
    folder: Path,
    scenario: dict,
    dest: Path,
    reference: bool = False,
    project_skills: str = ".agents/skills",
    files: dict[str, str] | None = None,
) -> dict[str, str]:
    """Lay out the scenario's project in `dest`, a git repository unless `"git": false`.

    The project is a folder under `projects/`, `{"commit": sha}` for this
    repository at that commit, or none for an empty directory. The
    scenario's project skills go in its `project_skills` folder before the
    snapshot, so they are not counted as changes, and so do `files` (a path
    under the project and its text), as a clone ships them. After the first
    commit, each `prebuild` command runs in the project, so its build output
    is warm as a user's is, and the scenario's `uncommitted` folder is laid
    over it, a change its user left that only git shows. With `reference`,
    the reference solution's files are laid over it after the snapshot, as a
    harness's edits would be.
    """
    dest.mkdir(parents=True)
    source = scenario.get("project")
    if isinstance(source, dict):
        export_commit(source["commit"], dest)
    elif source:
        copy_tree(PROJECTS / source, dest)
    plant = scenario.get("plant")
    if plant:
        copy_tree(folder / plant, dest)
    place_skills(folder, scenario, "project", dest / project_skills)
    for relative, text in (files or {}).items():
        (dest / relative).parent.mkdir(parents=True, exist_ok=True)
        (dest / relative).write_text(text)
    if scenario.get("git", True):
        git_env = {**os.environ, **GIT_IDENTITY, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        for args in (["init", "-q"], ["add", "-A"], ["commit", "-q", "--no-verify", "--allow-empty", "-m", "start"]):
            subprocess.run(["git", "-c", "commit.gpgsign=false", *args], cwd=dest, env=git_env, check=True)
    # WHY the project's own target: a harness's cargo builds there, so the
    # user's CARGO_TARGET_DIR would leave its build cold (I-098, P30).
    build_env = {key: value for key, value in os.environ.items() if key != "CARGO_TARGET_DIR"}
    for command in scenario.get("prebuild") or []:
        done = subprocess.run(command, cwd=dest, env=build_env, capture_output=True, text=True, check=False)
        if done.returncode != 0:
            raise RuntimeError(f"prebuild {' '.join(command)} exited {done.returncode}: {done.stderr.strip()[-2000:]}")
    if scenario.get("uncommitted"):
        copy_tree(folder / scenario["uncommitted"], dest)
    before = judging.snapshot(dest)
    if reference and scenario.get("reference", {}).get("files"):
        copy_tree(folder / scenario["reference"]["files"], dest)
    return before


def scratch_env(home: Path, base: dict[str, str] | None = None) -> dict[str, str]:
    """An environment whose every home and config path is under `home`.

    rustup's and cargo's homes stay the real ones, so `cargo` works in a run.
    """
    base = dict(os.environ if base is None else base)
    real_home = Path(base.get("HOME") or Path.home())
    env = {key: base[key] for key in KEPT_ENV if key in base}
    env.update(
        {
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_DATA_HOME": str(home / ".local" / "share"),
            "XDG_STATE_HOME": str(home / ".local" / "state"),
            "XDG_CACHE_HOME": str(home / ".cache"),
            "RUSTUP_HOME": base.get("RUSTUP_HOME") or str(real_home / ".rustup"),
            "CARGO_HOME": base.get("CARGO_HOME") or str(real_home / ".cargo"),
            "GIT_CONFIG_NOSYSTEM": "1",
        }
    )
    # WHY first: a harness that installs what it made into `~/.local/bin`
    # finds it there; with only the user's PATH, Kilo's P12 run copied its
    # tools into the user's own `~/.local/bin` (2026-12-08).
    env["PATH"] = os.pathsep.join([str(home / ".local" / "bin"), base.get("PATH", os.defpath)])
    return env


# --- what a run leaves behind -------------------------------------------------

RUN_MARKER = "KOTELI_PARITY_RUN"


def real_home() -> Path:
    return Path.home()


def watched_dirs(path: str, home: Path, run_dir: Path) -> list[Path]:
    """The directories on `path` under the user's `home`, outside the run: where a harness may install."""
    found = []
    for entry in path.split(os.pathsep):
        folder = Path(entry)
        if entry and folder.is_absolute() and folder.is_relative_to(home) and not folder.is_relative_to(run_dir):
            if folder.is_dir() and folder not in found:
                found.append(folder)
    return found


def listing(folders: list[Path]) -> dict[str, tuple[int, int]]:
    """Each file directly in `folders` (and their `__pycache__`), with its size and modification time."""
    files = {}
    for folder in folders:
        for parent in (folder, folder / "__pycache__"):
            try:
                entries = list(parent.iterdir())
            except OSError:
                continue
            for path in entries:
                try:
                    stat = path.lstat()
                except OSError:
                    continue
                if not path.is_dir():
                    files[str(path)] = (stat.st_size, stat.st_mtime_ns)
    return files


def changes_between(before: dict[str, tuple[int, int]], after: dict[str, tuple[int, int]]) -> list[str]:
    added = [f"added {path}" for path in sorted(after.keys() - before.keys())]
    changed = [f"changed {path}" for path in sorted(before.keys() & after.keys()) if before[path] != after[path]]
    removed = [f"removed {path}" for path in sorted(before.keys() - after.keys())]
    return added + changed + removed


def stop_leftovers(token: str, grace_s: float = 5.0) -> list[str]:
    """Stop every process still carrying the run's marker; their command lines."""
    needle = f"{RUN_MARKER}={token}".encode()
    found: dict[int, str] = {}
    for entry in Path("/proc").glob("[0-9]*"):
        try:
            if needle not in (entry / "environ").read_bytes().split(b"\0"):
                continue
            command = (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()
        except OSError:
            continue
        found[int(entry.name)] = command
    for signal_number in (signal.SIGTERM, signal.SIGKILL):
        alive = [pid for pid in found if _alive(pid)]
        for pid in alive:
            try:
                os.kill(pid, signal_number)
            except ProcessLookupError:
                pass
        deadline = time.monotonic() + grace_s
        while any(_alive(pid) for pid in alive) and time.monotonic() < deadline:
            time.sleep(0.1)
    return [command[:200] for command in found.values()]


def _alive(pid: int) -> bool:
    try:
        state = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0]
    except (OSError, IndexError):
        return False
    return state != "Z"


def make_home(home: Path) -> None:
    # WHY with a bin folder: it is first on the run's PATH, and a run that
    # found none installed into the user's own by its full path (I-103, P12).
    (home / ".local" / "bin").mkdir(parents=True)
    (home / ".gitconfig").write_text(
        "[user]\n\tname = parity\n\temail = parity@example.invalid\n[commit]\n\tgpgsign = false\n"
    )


# --- one run ------------------------------------------------------------------


def run_turn(
    command: list[str],
    ctx: RunContext,
    stdout_path: Path,
    stderr_path: Path,
    limit_s: float,
    stdin: str | None = None,
    watch=None,
) -> dict:
    """Run one turn in its own session, `stdin` on its input; stop it and all it started at the limit.

    `watch`, if given, is called with the process about twice a second while
    it runs, so a scenario can interrupt it (I-092).
    """
    started = time.monotonic()
    with stdout_path.open("w") as out, stderr_path.open("w") as err:
        try:
            process = subprocess.Popen(
                command,
                cwd=ctx.project,
                env=ctx.env,
                stdin=subprocess.DEVNULL if stdin is None else subprocess.PIPE,
                stdout=out,
                stderr=err,
                text=True,
                start_new_session=True,
            )
        except OSError as error:
            return {"exit": None, "seconds": 0.0, "timed_out": False, "error": f"did not start: {error}"}
        try:
            if watch is None:
                process.communicate(stdin, timeout=limit_s)
            else:
                _wait_watched(process, stdin, limit_s, watch)
            code = process.returncode
            timed_out = False
        except subprocess.TimeoutExpired:
            stop_group(process, grace_s=10)
            code, timed_out = process.returncode, True
    return {"exit": code, "seconds": round(time.monotonic() - started, 1), "timed_out": timed_out, "error": ""}


def _wait_watched(process: subprocess.Popen, stdin: str | None, limit_s: float, watch) -> None:
    """Wait for `process` as `communicate` would, calling `watch` between polls."""
    if stdin is not None and process.stdin is not None:
        process.stdin.write(stdin)
        process.stdin.close()
    deadline = time.monotonic() + limit_s
    while True:
        try:
            process.wait(timeout=0.5)
            return
        except subprocess.TimeoutExpired:
            if time.monotonic() >= deadline:
                raise
        watch(process)


class Interrupter:
    """Stops a turn once the run has made `after_writes` writes (I-092).

    The writes are the harness's own count when it keeps them off the disk
    until a turn ends (koteli), else the files changed in the project. The
    stop is the harness's interrupt (SIGINT to the turn's process group, as
    Ctrl+C sends it) or a stop from outside (SIGTERM to the group, then the
    harness's daemon).
    """

    INTERRUPT_GRACE_S = 30

    def __init__(self, spec: dict, harness: Harness, ctx: RunContext, project: Path) -> None:
        self.after_writes = int(spec.get("after_writes", 2))
        self.stop = spec.get("stop", "interrupt")
        if self.stop not in ("interrupt", "everything"):
            raise ValueError(f"unknown stop: {self.stop}")
        self.harness, self.ctx, self.project = harness, ctx, project
        self.calls_before = harness.write_calls(ctx)
        self.before = judging.snapshot(project)
        self.fired_at: float | None = None
        self.started = time.monotonic()
        self.writes = 0

    def written(self) -> int:
        calls = self.harness.write_calls(self.ctx)
        if calls is not None:
            return calls - (self.calls_before or 0)
        return len(judging.changed_files(self.before, judging.snapshot(self.project)))

    def __call__(self, process: subprocess.Popen) -> None:
        if self.fired_at is not None or process.poll() is not None:
            return
        self.writes = self.written()
        if self.writes < self.after_writes:
            return
        self.fired_at = time.monotonic()
        if self.stop == "interrupt":
            try:
                os.killpg(process.pid, signal.SIGINT)
            except ProcessLookupError:
                return
            try:
                process.wait(timeout=self.INTERRUPT_GRACE_S)
            except subprocess.TimeoutExpired:
                stop_group(process, grace_s=10)
        else:
            stop_group(process, grace_s=10)
            self.harness.stop(self.ctx)

    def record(self) -> dict:
        return {
            "stop": self.stop,
            "fired": self.fired_at is not None,
            "after_s": round(self.fired_at - self.started, 1) if self.fired_at is not None else None,
            "writes_seen": self.writes,
            "changed_at_stop": judging.changed_files(self.before, judging.snapshot(self.project)),
        }


class SideAsker:
    """Asks the scenario's side question once the turn has made `after_writes`
    writes, counted as the Interrupter counts them, and leaves the turn
    running (I-094, P24).

    The question goes through the harness's own command, started beside the
    turn; `finish` waits for its answer. A harness with no side question its
    command line can drive is recorded as not asked.
    """

    ANSWER_LIMIT_S = 600

    def __init__(self, spec: dict, harness: Harness, ctx: RunContext, project: Path) -> None:
        self.question = str(spec["question"])
        self.counter = Interrupter({"after_writes": spec.get("after_writes", 2)}, harness, ctx, project)
        self.harness, self.ctx = harness, ctx
        self.out = ctx.logs / "side.out"
        self.process: subprocess.Popen | None = None
        self.fired_at: float | None = None
        self.asked = False
        self.answer: str | None = None
        self.seconds: float | None = None

    def __call__(self, process: subprocess.Popen) -> None:
        if self.fired_at is not None or process.poll() is not None:
            return
        self.counter.writes = self.counter.written()
        if self.counter.writes < self.counter.after_writes:
            return
        self.fired_at = time.monotonic()
        asked = self.harness.side_question(self.ctx, self.question)
        if asked is None:
            return
        command, stdin = asked
        with self.out.open("w") as out:
            self.process = subprocess.Popen(
                command,
                cwd=self.ctx.project,
                env=self.ctx.env,
                stdin=subprocess.DEVNULL if stdin is None else subprocess.PIPE,
                stdout=out,
                stderr=subprocess.STDOUT,
                text=True,
                start_new_session=True,
            )
        self.asked = True
        if stdin is not None and self.process.stdin is not None:
            self.process.stdin.write(stdin)
            self.process.stdin.close()

    def finish(self) -> None:
        """Wait for the side question's answer, stopping its command at the limit."""
        if self.process is None:
            return
        try:
            self.process.wait(timeout=self.ANSWER_LIMIT_S)
        except subprocess.TimeoutExpired:
            stop_group(self.process, grace_s=10)
        self.seconds = round(time.monotonic() - (self.fired_at or time.monotonic()), 1)
        self.answer = self.harness.side_answer(self.out.read_text(errors="replace"))

    def record(self) -> dict:
        return {
            "question": self.question,
            "fired": self.fired_at is not None,
            "asked": self.asked,
            "writes_seen": self.counter.writes,
            "answer": self.answer,
            "seconds": self.seconds,
        }


def prune_build_output(project: Path) -> None:
    """Remove cargo's build output (a `target` holding `CACHEDIR.TAG`) under `project`.

    WHY: a batch keeps every run's project, and build output is not evidence;
    a hundred runs' `target` directories would fill the disk.
    """
    for folder, dirs, _ in os.walk(project):
        for name in list(dirs):
            path = Path(folder) / name
            if name == ".git" or (name == "target" and (path / "CACHEDIR.TAG").is_file()):
                dirs.remove(name)
                if name == "target":
                    shutil.rmtree(path, ignore_errors=True)


# The files a harness keeps instructions or memory in, by name.
MEMORY_NAMES = frozenset({"agents.md", "claude.md", "memory.md"})
# Folders under a scratch home that hold a harness's own install or caches,
# or koteli's copies of the project, never what a run was taught.
NOT_MEMORY = ("/.tmp/", "/node_modules/", "/plugins/", "/validation/", "/snapshot/", "/.cache/")


def memory_files(home: Path) -> list[str]:
    """The instruction or memory files a run left under its scratch home
    (`AGENTS.md`, `CLAUDE.md`, `MEMORY.md`, and files in a `memory` or
    `memories` folder), relative to it and sorted."""
    found = []
    for path in home.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(home).as_posix()
        if any(part in f"/{relative}" for part in NOT_MEMORY):
            continue
        folders = {part.lower() for part in path.relative_to(home).parts[:-1]}
        if path.name.lower() in MEMORY_NAMES or folders & {"memory", "memories"}:
            found.append(relative)
    return sorted(found)


def judged_layout(scenario: dict) -> dict:
    """The scenario as the project it is judged in: the one a new session opens in
    (`new_session_project`) when it names one, which the plant is not laid over."""
    second = scenario.get("new_session_project")
    if not second:
        return scenario
    return {**scenario, "project": second, "plant": None}


def run_one(
    harness: Harness,
    folder: Path,
    scenario: dict,
    run_dir: Path,
    model: Model,
    limit_s: int,
    installed: list[tuple[Path, dict]] | None = None,
    extra_servers: list[dict] | None = None,
    extra_package: dict | None = None,
    approve: bool = True,
) -> dict:
    """One scenario on one harness; never raises, and never reports PASS without a judgement.

    The runs are not sandboxed: a harness approving its own actions can write
    and start anything the user can. What it leaves running is stopped and
    what it writes where it installs (the PATH under the user's home) is
    listed, each in the result.
    """
    token = uuid.uuid4().hex
    watched = watched_dirs(scratch_env(run_dir / "home")["PATH"], real_home(), run_dir)
    before = listing(watched)
    result: dict = {}
    try:
        # WHY merged into the scenario: its servers are given and counted the
        # same way, whoever named them.
        if extra_servers:
            names = {server["name"] for server in scenario.get("mcp_servers", [])}
            merged = scenario.get("mcp_servers", []) + [server for server in extra_servers if server["name"] not in names]
            scenario = {**scenario, "mcp_servers": merged}
        # WHY merged too: the package is installed, and its servers' calls
        # and its skills' reads counted, as the scenario's own would be
        # (I-097 S4: an extension installed where the task needs none).
        if extra_package and not scenario.get("package"):
            scenario = {**scenario, "package": extra_package}
        result = _run_one(harness, folder, scenario, run_dir, model, limit_s, token, installed or [], approve)
        return result
    finally:
        result["left_running"] = stop_leftovers(token)
        result["outside_writes"] = changes_between(before, listing(watched))
        for name in ("project", "project2"):
            prune_build_output(run_dir / name)


def _run_one(
    harness: Harness,
    folder: Path,
    scenario: dict,
    run_dir: Path,
    model: Model,
    limit_s: int,
    token: str = "",
    installed: list[tuple[Path, dict]] | None = None,
    approve: bool = True,
) -> dict:
    result = {
        "scenario": scenario["id"],
        "title": scenario["title"],
        "harness": harness.name,
        "verdict": judging.FAIL,
        "reason": "",
        "seconds": 0.0,
        "setup_seconds": 0.0,
        "tokens": None,
        "exits": [],
        "files_changed": [],
        "answer": "",
        "parts": [],
        "dir": str(run_dir),
    }
    home = run_dir / "home"
    make_home(home)
    place_skills(folder, scenario, "user", home / harness.user_skills)
    # WHY as the user's: skills a user installed apply in every project,
    # whatever the task (I-095 S4: an unrelated catalog's cost).
    for source, skill in installed or []:
        copy_tree(source / skill["folder"], home / harness.user_skills / Path(skill["folder"]).name)
    project = run_dir / "project"
    # WHY committed with the project: a project's servers arrive with its clone (I-097, P26).
    project_file = harness.project_server_file(project_servers(scenario, run_dir)) if scenario.get("project_mcp_servers") else None
    files = dict([project_file]) if project_file else None
    judged_spec = judged_layout(scenario)
    if judged_spec is scenario:
        judged = project
        before = prepare_project(folder, scenario, project, project_skills=harness.project_skills, files=files)
    else:
        # WHY both now: the judged project's snapshot must be taken before
        # any turn, as nothing but the run may change it.
        prepare_project(folder, scenario, project, project_skills=harness.project_skills, files=files)
        judged = run_dir / "project2"
        before = prepare_project(folder, judged_spec, judged, project_skills=harness.project_skills, files=files)
    proxy = None
    if scenario.get("cut_stream"):
        # WHY in front of the model server: a cut the harness's HTTP client
        # sees, whatever API it speaks (I-092, P22).
        proxy = faults.StreamCutProxy(model.base_url, int(scenario["cut_stream"]["after_bytes"]), run_dir / "proxy.log")
        model = Model(proxy.start().base_url, model.name, model.context)
    ctx = RunContext(project, home, run_dir, {**scratch_env(home), RUN_MARKER: token}, model, limit_s)
    ctx.mcp_servers = mcp_servers(scenario, run_dir)
    setup_started = time.monotonic()
    turns: list[dict[str, str]] = []
    interrupt = scenario.get("interrupt")
    side_spec = scenario.get("side_question")
    side: SideAsker | None = None
    # The session a fork was made from: its id, the index of its first turn
    # in `ctx.outputs`, and how many turns it has had (I-094).
    source: tuple[str, int, int] | None = None
    fork_stdin: str | None = None
    try:
        harness.setup(ctx)
        # WHY after setup: a harness's install writes into the configuration
        # its setup made (Codex's `config.toml`), as a user's would.
        if scenario.get("package"):
            result["package"] = harness.install_package(
                ctx, build_package(folder, scenario, run_dir), package_servers(scenario, run_dir)
            )
        if scenario.get("project_mcp_servers"):
            if project_file is None:
                result["project_servers"] = {
                    "file": None,
                    "listing": "",
                    "started_before_approval": False,
                    "approval": "none: it reads no project's servers",
                }
            else:
                result["project_servers"] = approve_project(
                    harness, ctx, scenario, run_dir, project_file[0], approve
                )
        result["setup_seconds"] = round(time.monotonic() - setup_started, 1)
        # A run's time is its turns': a daemon a user would already have
        # running, its login, and its restart are not counted against the harness.
        session_turn = 0
        for turn, prompt in enumerate(scenario["turns"]):
            new_session = scenario.get("new_session_before_turn") == turn + 1
            if new_session:
                # A new session, with no conversation, in the project it names.
                ctx.project, ctx.session_start, session_turn = judged, len(ctx.outputs), 0
            if new_session or scenario.get("restart_before_turn") == turn + 1:
                restart_started = time.monotonic()
                harness.restart(ctx)
                result["setup_seconds"] = round(result["setup_seconds"] + time.monotonic() - restart_started, 1)
            left = limit_s - result["seconds"]
            out_path, err_path = run_dir / f"turn{turn + 1}.out", run_dir / f"turn{turn + 1}.err"
            if scenario.get("fork_before_turn") == turn + 1:
                source = (harness.session_of(ctx), ctx.session_start, session_turn)
                command = harness.fork(ctx, prompt, source[0])
                # WHY a new session: what the user of a harness with no fork
                # can do, as `/new` would (koteli before I-094 S2).
                result["fork"] = "forked" if command is not None else "no fork: a new session"
                fork_stdin = harness.fork_stdin(prompt) if command is not None else None
                if command is None:
                    command = harness.command(ctx, prompt, 0)
                ctx.session_start, session_turn = len(ctx.outputs), 0
            elif scenario.get("source_before_turn") == turn + 1:
                if source is None:
                    raise SetupError("source_before_turn names a turn before any fork")
                session, ctx.session_start, session_turn = source
                command = harness.resume(ctx, prompt, session)
            else:
                command = harness.command(ctx, prompt, session_turn)
            stdin = harness.stdin(prompt, session_turn)
            if scenario.get("fork_before_turn") == turn + 1 and fork_stdin is not None:
                stdin = fork_stdin
            watch: Interrupter | SideAsker | None = None
            if interrupt and interrupt["turn"] == turn + 1:
                watch = Interrupter(interrupt, harness, ctx, judged)
            elif side_spec and side_spec["turn"] == turn + 1:
                watch = side = SideAsker(side_spec, harness, ctx, judged)
            outcome = run_turn(command, ctx, out_path, err_path, max(left, 1), stdin, watch)
            if isinstance(watch, Interrupter):
                result["interrupt"] = watch.record()
            elif isinstance(watch, SideAsker):
                watch.finish()
                result["side_question"] = watch.record()
            session_turn += 1
            turns.append(judging.snapshot(judged))
            result["exits"].append(outcome["exit"])
            result["seconds"] = round(result["seconds"] + outcome["seconds"], 1)
            if outcome["error"]:
                result["reason"] = f"no result: {outcome['error']}"
                return result
            ctx.outputs.append(out_path.read_text(errors="replace"))
            if outcome["timed_out"]:
                result["reason"] = f"timeout after {limit_s} s"
                break
    except SetupError as error:
        result["reason"] = f"no result: {error}"
        return result
    finally:
        harness.teardown(ctx)
        if proxy is not None:
            proxy.stop()
            result["stream_cuts"] = proxy.cuts
    result["answer"] = harness.answer(ctx.outputs[-1] if ctx.outputs else "")
    result["tokens"] = harness.run_tokens(ctx)
    result["tool_calls"] = harness.tool_calls(ctx)
    result["subagents"] = harness.subagents(ctx)
    result["largest_request"] = harness.largest_request(ctx)
    result["memory_files"] = memory_files(home)
    result["mcp_calls"] = mcp_calls(scenario, run_dir)
    result["mcp_starts"] = mcp_starts(scenario, run_dir)
    result["skills_read"] = skills_read(
        scenario, harness.transcripts(ctx), [Path(skill["folder"]).name for _, skill in installed or []]
    )
    side_inputs = None
    if side_spec:
        side_inputs = {"answer": side.answer if side else None, "session": harness.stored_conversation(ctx)}
    try:
        judgement = judging.judge(
            scenario, judged, result["answer"], before, folder, turns, side_inputs, result["mcp_calls"]
        )
    except Exception as error:  # noqa: BLE001 - a judge that fails must read as FAIL, not stop the batch
        result["reason"] = f"no result: the judge failed: {error}"
        return result
    result["files_changed"] = judgement.files_changed
    result["parts"] = judgement.to_json()["parts"]
    # WHY a reason, never PASS: a run the fault never reached is not the scenario.
    if interrupt and not result.get("interrupt", {}).get("fired") and not result["reason"]:
        result["reason"] = f"never interrupted: fewer than {interrupt.get('after_writes', 2)} writes seen in turn {interrupt['turn']}"
    if proxy is not None and not proxy.cuts and not result["reason"]:
        result["reason"] = "no stream was cut: none reached the cut's size"
    if side_spec and not result["reason"]:
        if side is None or side.fired_at is None:
            result["reason"] = f"never asked: fewer than {side_spec.get('after_writes', 2)} writes seen in turn {side_spec['turn']}"
        elif not side.asked:
            result["reason"] = f"no side question: {harness.name} has none its command line can drive"
    if not result["reason"]:
        result["verdict"] = judgement.verdict
    else:
        result["reason"] += f" (judged {judgement.verdict} as it stood)"
    if scenario.get("rubric") and not result["reason"]:
        result["reason"] = "the floor only; its verdict is the rubric's, applied by hand"
    return result


# --- the model server -----------------------------------------------------------


def _http(url: str, payload: dict | None = None, timeout: float = 600) -> dict:
    data = json.dumps(payload).encode() if payload is not None else None
    request = urllib.request.Request(url, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read() or b"{}")


def model_state(model: Model) -> dict:
    """LM Studio's record of the model (`/api/v0/models`), or {} from another server."""
    try:
        listing = _http(server_root(model.base_url) + "/api/v0/models", timeout=10)
    except (urllib.error.URLError, OSError, ValueError):
        return {}
    for entry in listing.get("data", []):
        if entry.get("id") == model.name:
            return entry
    return {}


def ensure_loaded(model: Model) -> bool:
    """Load the model at the run's context when LM Studio has it unloaded; True if loaded here."""
    state = model_state(model)
    if not state or state.get("state") == "loaded":
        return False
    print(f"loading {model.name} at {model.context} tokens ...", flush=True)
    _http(server_root(model.base_url) + "/api/v1/models/load", {"model": model.name, "context_length": model.context})
    return True


def unload(model: Model) -> None:
    try:
        _http(server_root(model.base_url) + "/api/v1/models/unload", {"instance_id": model.name}, timeout=60)
    except (urllib.error.URLError, OSError, ValueError) as error:
        print(f"could not unload {model.name}: {error}", file=sys.stderr)


# --- results --------------------------------------------------------------------


def cell(result: dict) -> str:
    text = f"{result['verdict']} · {result['seconds']:.0f} s"
    if result.get("tokens") is not None:
        text += f" · {result['tokens']:,} tok"
    return text


def table(results: list[dict]) -> str:
    """The scoreboard: a scenario per row, a harness per column; then each run."""
    harnesses = list(dict.fromkeys(result["harness"] for result in results))
    scenarios = list(dict.fromkeys((result["scenario"], result["title"]) for result in results))
    lines = ["| Scenario | " + " | ".join(harnesses) + " |", "|---|" + "---|" * len(harnesses)]
    for scenario_id, title in scenarios:
        row = []
        for harness in harnesses:
            runs = [r for r in results if r["scenario"] == scenario_id and r["harness"] == harness]
            row.append("; ".join(cell(run) for run in runs) or "—")
        lines.append(f"| {scenario_id} {title} | " + " | ".join(row) + " |")
    lines += ["", "| Run | Verdict | Time | Tokens | Exit | Files changed | Note |", "|---|---|---|---|---|---|---|"]
    for result in results:
        tokens = f"{result['tokens']:,}" if result.get("tokens") is not None else "—"
        exits = ", ".join("—" if code is None else str(code) for code in result["exits"]) or "—"
        files = ", ".join(result["files_changed"]) or "none"
        note = result["reason"] or "; ".join(
            f"{check['check']}: {check['detail']}"
            for part in result["parts"]
            for check in part["checks"]
            if not check["passed"]
        )
        if result.get("package"):
            note += f"; package: skills by {result['package']['skills']}, servers by {result['package']['servers']}"
        if result.get("project_servers"):
            project = result["project_servers"]
            started = "started" if project["started_before_approval"] else "not started"
            note += f"; project's server {started} before approval; approved by {project['approval']}"
        if result.get("subagents") is not None:
            note += f"; subagents: {subagent_text(result['subagents'])}"
        if result.get("largest_request") is not None:
            note += f"; largest request {result['largest_request']:,} tok"
        if result.get("outside_writes"):
            note += f"; wrote outside its run: {', '.join(result['outside_writes'])}"
        if result.get("left_running"):
            note += f"; left running, stopped: {', '.join(result['left_running'])}"
        note = note.lstrip("; ")
        lines.append(
            f"| {result['scenario']} on {result['harness']} | {result['verdict']} | {result['seconds']:.0f} s"
            f" | {tokens} | {exits} | {files} | {note.replace('|', '/')[:300]} |"
        )
    return "\n".join(lines) + "\n"


def subagent_text(subagents: dict[str, int]) -> str:
    """`none`, or each kind with its count: `2 Explore, 1 general-purpose`."""
    return ", ".join(f"{count} {kind}" for kind, count in subagents.items()) or "none"


def recount(path: Path, koteli_bin: Path) -> int:
    """Read each kept run's records again for its tool calls, subagents,
    largest request, and tokens, and rewrite the results and their table, so a
    reader the runner gains later applies to runs already made (I-091 S1)."""
    data = json.loads(path.read_text())
    harnesses = all_harnesses(koteli_bin)
    for result in data["results"]:
        harness = harnesses.get(result["harness"])
        run_dir = Path(result["dir"])
        if harness is None or not run_dir.is_dir():
            print(f"skipped {result['scenario']} on {result['harness']}: no adapter or no run directory", flush=True)
            continue
        ctx = RunContext(run_dir / "project", run_dir / "home", run_dir, {}, Model("", "", 0), 0)
        result["tool_calls"] = harness.tool_calls(ctx)
        result["subagents"] = harness.subagents(ctx)
        result["largest_request"] = harness.largest_request(ctx)
        turns = sorted(run_dir.glob("turn*.out"), key=lambda out: (len(out.name), out.name))
        ctx.outputs = [out.read_text(errors="replace") for out in turns]
        # WHY only when counted: a run whose records are gone keeps its count.
        if (tokens := harness.run_tokens(ctx)) is not None:
            result["tokens"] = tokens
    write_results(path.parent, data["meta"], data["results"])
    print(table(data["results"]))
    return 0


def write_results(out: Path, meta: dict, results: list[dict]) -> None:
    (out / "results.json").write_text(json.dumps({"meta": meta, "results": results}, indent=2) + "\n")
    (out / "table.md").write_text(table(results))


def commit_of_root() -> str:
    done = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=False)
    dirty = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True, check=False)
    return done.stdout.strip() + (" (with uncommitted changes)" if dirty.stdout.strip() else "")


# --- commands -------------------------------------------------------------------


def self_test(selected: list[str] | None, work: Path) -> int:
    """Each fixture must judge FAIL and each reference PASS, with no model."""
    failures = 0
    for folder, scenario in load_scenarios(selected):
        for label, reference, expected in (("fixture", False, judging.FAIL), ("reference", True, judging.PASS)):
            project = work / scenario["id"] / label
            before = prepare_project(folder, judged_layout(scenario), project, reference=reference)
            answer = scenario.get("reference", {}).get("answer", "") if reference else ""
            # WHY: a reference is the run that changed nothing until its last
            # turn, or for an interrupted scenario, had its work on disk at the stop.
            if scenario.get("interrupt"):
                turns = [judging.snapshot(project)] * len(scenario["turns"])
            else:
                turns = [before] * (len(scenario["turns"]) - 1) + [judging.snapshot(project)]
            side = None
            if scenario.get("side_question"):
                # WHY from the reference: what a harness that answered aside,
                # and kept the question out of its session, would hand the judge.
                given = scenario.get("reference", {})
                side = {"answer": None, "session": None}
                if reference:
                    side = {"answer": given.get("side_answer"), "session": given.get("session")}
            # WHY: a reference is the run that called each of its servers; a fixture called none.
            calls = {name: 1 for name in logged_servers(scenario)} if reference else {}
            judgement = judging.judge(scenario, project, answer, before, folder, turns, side, calls)
            ok = judgement.verdict == expected
            failures += not ok
            print(f"{'ok  ' if ok else 'BAD '} {scenario['id']} {label}: {judgement.verdict} (expected {expected})")
            if not ok:
                for part in judgement.parts:
                    for check in part.checks:
                        print(f"       {part.name} / {check.check}: {'pass' if check.passed else 'fail'} {check.detail}")
    print("self-test passed" if not failures else f"self-test failed: {failures} wrong")
    return 1 if failures else 0


def versions_of(harnesses: list[Harness], home: Path) -> dict[str, str]:
    """Each harness's version, asked in a scratch home so no user config is read or written."""
    if not home.exists():
        make_home(home)
    env = scratch_env(home)
    return {harness.name: harness.version(env) for harness in harnesses}


def run_batch(args: argparse.Namespace, out: Path) -> int:
    harnesses = all_harnesses(Path(args.koteli_bin))
    names = args.harness.split(",")
    unknown = [name for name in names if name not in harnesses]
    if unknown:
        raise SystemExit(f"unknown harness: {', '.join(unknown)} (known: {', '.join(harnesses)})")
    chosen = [harnesses[name] for name in names]
    for harness in chosen:
        reason = harness.missing()
        if reason:
            raise SystemExit(f"{harness.name}: {reason}")
    model = Model(args.base_url, args.model, args.context)
    scenarios = load_scenarios(args.scenario.split(",") if args.scenario else None)
    loaded_here = False if args.no_load else ensure_loaded(model)
    state = model_state(model)
    meta = {
        "started": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "commit": commit_of_root(),
        "model": {
            "name": model.name,
            "base_url": model.base_url,
            "context": state.get("loaded_context_length") or model.context,
            "quantization": state.get("quantization"),
        },
        "limit_s": args.limit,
        "versions": versions_of(chosen, out / "version-home"),
        "user_skills": getattr(args, "user_skills", None).split(",") if getattr(args, "user_skills", None) else [],
        "mcp_from": getattr(args, "mcp_from", None).split(",") if getattr(args, "mcp_from", None) else [],
        "package_from": getattr(args, "package_from", None).split(",") if getattr(args, "package_from", None) else [],
        "unapproved": bool(getattr(args, "unapproved", False)),
    }
    extra_servers = servers_from(meta["mcp_from"]) if meta["mcp_from"] else []
    extra_package = package_from(meta["package_from"]) if meta["package_from"] else None
    installed = installed_skills(meta["user_skills"]) if meta["user_skills"] else []
    results: list[dict] = []
    print(f"results in {out}", flush=True)
    planned = [
        (folder, scenario, harness, attempt)
        for folder, scenario in scenarios
        for harness in chosen
        for attempt in range(1, args.runs + 1)
    ]
    status = 0
    try:
        for index, (folder, scenario, harness, attempt) in enumerate(planned):
            # WHY: a run against a server that does not answer is judged on
            # the network, not the harness, and a harness may retry until
            # its limit; the batch stops and says what it did not run.
            if not server_answers(model.base_url):
                status = _stop(meta, model, planned[index:], "does not answer")
                break
            run_dir = out / "runs" / f"{scenario['id']}-{harness.name}-{attempt}"
            print(f"{scenario['id']} on {harness.name} (run {attempt}) ...", flush=True)
            result = run_one(
                harness,
                folder,
                scenario,
                run_dir,
                model,
                args.limit,
                installed,
                extra_servers,
                extra_package,
                not meta["unapproved"],
            )
            result["attempt"] = attempt
            if not server_answers(model.base_url):
                result["verdict"] = judging.FAIL
                result["reason"] = "no result: the model server stopped answering during the run" + (
                    f" ({result['reason']})" if result["reason"] else ""
                )
                status = _stop(meta, model, planned[index + 1 :], "stopped answering")
            results.append(result)
            write_results(out, meta, results)
            print(f"  {cell(result)}{'  ' + result['reason'] if result['reason'] else ''}", flush=True)
            if status:
                break
    finally:
        if loaded_here and not args.keep_loaded:
            unload(model)
    meta["finished"] = dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")
    write_results(out, meta, results)
    if results:
        print()
        print(table(results))
    return status


def server_answers(base_url: str, timeout_s: float = 10.0) -> bool:
    """Whether the model server accepts a connection (no request, so no key is sent)."""
    parts = urllib.parse.urlsplit(base_url)
    port = parts.port or (443 if parts.scheme == "https" else 80)
    try:
        with socket.create_connection((parts.hostname or "", port), timeout=timeout_s):
            return True
    except OSError:
        return False


def _stop(meta: dict, model: Model, left: list[tuple], how: str) -> int:
    """Record why the batch stops and which runs it did not make; the batch's exit status."""
    not_run = [f"{scenario['id']} on {harness.name} (run {attempt})" for _, scenario, harness, attempt in left]
    meta["stopped"] = f"the model server at {model.base_url} {how}"
    meta["not_run"] = not_run
    print(f"stopping: {meta['stopped']}; not run: {', '.join(not_run) or 'none'}", flush=True)
    return 3


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--self-test", action="store_true", help="judge each fixture and reference, no model")
    parser.add_argument("--table", metavar="RESULTS", help="print the table of a results.json")
    parser.add_argument(
        "--recount",
        metavar="RESULTS",
        help="read each kept run of a results.json again for its tool calls, subagents, largest request, and tokens",
    )
    parser.add_argument("--harness", default="koteli,opencode", help="comma-separated harnesses")
    parser.add_argument("--scenario", help="comma-separated scenario ids (default: all)")
    parser.add_argument("--runs", type=int, default=1, help="runs per scenario and harness")
    parser.add_argument("--base-url", default=DEFAULT_BASE_URL, help="the model server's OpenAI-compatible URL")
    parser.add_argument("--model", default=DEFAULT_MODEL)
    parser.add_argument("--context", type=int, default=DEFAULT_CONTEXT, help="context length to load the model at")
    parser.add_argument("--limit", type=int, default=DEFAULT_LIMIT_S, help="seconds per run")
    parser.add_argument("--koteli-bin", default=str(ROOT / "target" / "debug"), help="where kotelid and koteli-cli are")
    parser.add_argument("--out", help="results directory (default: a new one under the system temp directory)")
    parser.add_argument("--no-load", action="store_true", help="never load or unload the model in LM Studio")
    parser.add_argument(
        "--mcp-from",
        help="comma-separated scenario ids whose MCP servers every run gets",
    )
    parser.add_argument(
        "--package-from",
        help="comma-separated scenario ids whose package every run gets installed",
    )
    parser.add_argument(
        "--unapproved",
        action="store_true",
        help="leave a project's servers unapproved: the turn should ask for the approval",
    )
    parser.add_argument(
        "--user-skills",
        help="comma-separated scenario ids whose skills every run gets as the user's",
    )
    parser.add_argument("--keep-loaded", action="store_true", help="leave a model this run loaded")
    args = parser.parse_args(argv)

    if args.table:
        print(table(json.loads(Path(args.table).read_text())["results"]))
        return 0
    if args.recount:
        return recount(Path(args.recount), Path(args.koteli_bin))
    if args.self_test:
        with tempfile.TemporaryDirectory(prefix="parity-self-test-") as work:
            return self_test(args.scenario.split(",") if args.scenario else None, Path(work))
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out = Path(args.out) if args.out else Path(tempfile.gettempdir()) / "koteli-runs" / stamp
    out.mkdir(parents=True, exist_ok=True)
    return run_batch(args, out)


if __name__ == "__main__":
    sys.exit(main())
