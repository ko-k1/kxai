"""One adapter per coding harness: how it is pointed at the model and run.

Each adapter runs the harness non-interactively in a project, in a scratch
home the runner made, with the harness's own approval of every action. It
reads the final answer, and the harness's own token count where it reports
one, from what the harness printed.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path


ANSI = re.compile(r"\x1b\[[0-9;]*m")
# One chat model call in kotelid's log: `chat model turn done turn=0 … input_tokens=3921 output_tokens=52`.
# One chat tool call in kotelid's log: `chat tool call done tool=read_file ok=true …`.
KOTELI_TOOL_CALL = re.compile(r"chat tool call done\b.*?\btool=([A-Za-z_]+)")
# A successful write: koteli stages it until the turn ends, so the project shows none yet.
KOTELI_WRITE = re.compile(r"chat tool call done\b.*?\btool=(?:write_file|edit_file)\b.*?\bok=true")
# A delegation the guard refused, before any task started (I-087 S3).
KOTELI_REFUSED_DELEGATION = re.compile(r"a delegation was refused\b")
# Each agent an `agent` call started, as the daemon logs it (I-091 S2, S3):
# an explorer one per call, change agents one per part.
KOTELI_EXPLORER = re.compile(r"an explorer starts\b")
KOTELI_CHANGE_AGENTS = re.compile(r"change agents start\b.*?\bparts=(\d+)")
# WHY the thinking on its own (I-103 S21): koteli logs it apart from its output, as opencode
# reports it, where the output pi reports holds it.
TOKENS = r"\binput_tokens=(\d+)\s+output_tokens=(\d+)(?:\s+reasoning_tokens=(\d+))?"
MODEL_CALL_TOKENS = re.compile(r"chat model turn done\b.*?" + TOKENS)
# An agent's model call, logged apart from the root's (I-091 S4).
AGENT_CALL_TOKENS = re.compile(r"agent model call done\b.*?" + TOKENS)


class SetupError(RuntimeError):
    """The harness could not be made ready for a run."""


@dataclass(frozen=True)
class Model:
    base_url: str  # OpenAI-compatible, ending in /v1
    name: str
    context: int


@dataclass
class RunContext:
    project: Path
    home: Path
    logs: Path
    env: dict[str, str]
    model: Model
    limit_s: int
    outputs: list[str] = field(default_factory=list)  # each finished turn's stdout
    # The scenario's MCP servers, each `{"name", "command", "args"}`, which
    # the harness gets in its own user-level configuration (I-096).
    mcp_servers: list[dict] = field(default_factory=list)
    session_start: int = 0  # the index in `outputs` of the current session's first turn
    # The project's own servers were approved by a flag on each turn (pi's `--approve`, I-097).
    approved: bool = False


# The name of the local marketplace the runner builds a scenario's package in (I-097, P25).
PACKAGE_MARKETPLACE = "parity"


class Harness:
    name = ""
    # Where the harness reads skills, as its own files document them: the
    # project's folder, under the project root, and the user's, under the
    # home. `.agents/skills` is the folder koteli (D24), pi, and Kilo read.
    project_skills = ".agents/skills"
    user_skills = ".agents/skills"

    def missing(self) -> str | None:
        """Why the harness cannot run here, or None."""
        return None

    def version(self, env: dict[str, str]) -> str:
        """The harness's version, asked in `env`, a scratch environment."""
        return ""

    def setup(self, ctx: RunContext) -> None:
        """Prepare the scratch home (config, a daemon) before the first turn."""

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        """The turn's command line; `turn` counts from 0 in the current session, so 0
        starts a new one, and `ctx.outputs` holds the earlier turns' stdout."""
        raise NotImplementedError

    def stdin(self, prompt: str, turn: int) -> str | None:
        """What the turn reads on stdin, or None for nothing."""
        return None

    def session_id(self, stdout: str) -> str | None:
        """The id of the session a turn ran in, from its stdout, or None."""
        return None

    def session_of(self, ctx: RunContext) -> str:
        """The current session's id, from its first turn (I-094's fork)."""
        found = self.session_id(ctx.outputs[ctx.session_start]) if len(ctx.outputs) > ctx.session_start else None
        if not found:
            raise SetupError(f"{self.name} printed no session id in the session's first turn")
        return found

    def resume(self, ctx: RunContext, prompt: str, session: str) -> list[str]:
        """A turn sent to `session` by its id, not to the newest session, as a
        turn after a fork goes back to the session it was made from (I-094)."""
        raise NotImplementedError

    def fork(self, ctx: RunContext, prompt: str, session: str) -> list[str] | None:
        """A turn that forks `session` into a new one, its history copied, and
        runs `prompt` there, by the harness's own command; None when the
        harness has no fork, so the runner opens a new session instead (I-094)."""
        return None

    def fork_stdin(self, prompt: str) -> str | None:
        """What a fork's turn reads on stdin, for a harness whose fork is a
        command typed into its chat; None for nothing."""
        return None

    def side_question(self, ctx: RunContext, question: str) -> tuple[list[str], str | None] | None:
        """The command, and its stdin, that asks `question` aside while the
        current session's turn runs, its answer on stdout; None when the
        harness has no side question its command line can drive (I-094, P24)."""
        return None

    def side_answer(self, stdout: str) -> str:
        """The side question's answer, from its command's stdout."""
        return stdout.strip()

    def stored_conversation(self, ctx: RunContext) -> str | None:
        """The current session's conversation as the harness stored it, as
        text, read when the run ends; None when this reads none (I-094, P24)."""
        return None

    def restart(self, ctx: RunContext) -> None:
        """Restart what runs between turns, in `ctx.project`, so the next turn has only
        what was stored; also called when a new session opens, possibly in another project.

        A harness whose every turn is its own process keeps nothing running,
        so it has nothing to restart.
        """

    def stop(self, ctx: RunContext) -> None:
        """Stop what runs between turns as a stop from outside would (SIGTERM),
        after the turn's own process was stopped (I-092, P21); `restart`
        starts it again. A harness whose every turn is its own process has
        nothing more to stop."""

    def write_calls(self, ctx: RunContext) -> int | None:
        """How many successful writes the run made, for a harness whose writes
        do not reach the project as each is made; None to count the files
        changed in the project instead (I-092's interrupt)."""
        return None

    def answer(self, stdout: str) -> str:
        """The final answer, from the last turn's stdout."""
        return stdout.strip()

    def tokens(self, stdout: str) -> int | None:
        """One turn's tokens, as the harness reports them, or None."""
        return None

    def run_tokens(self, ctx: RunContext) -> int | None:
        """The run's tokens: each turn's summed, or None when no turn reports any."""
        counted = [tokens for tokens in map(self.tokens, ctx.outputs) if tokens is not None]
        return sum(counted) if counted else None

    def tool_calls(self, ctx: RunContext) -> dict[str, int] | None:
        """The run's tool calls by name, most frequent first, read from the
        harness's own session record in the scratch home; None when there is
        none this reads."""
        return None

    def transcripts(self, ctx: RunContext) -> list[Path]:
        """The files in the scratch home holding the run's conversation as the
        harness kept it, where a skill's body appears once the harness loaded
        it into the conversation; empty when it keeps none."""
        return []

    def subagents(self, ctx: RunContext) -> dict[str, int] | None:
        """The subagents the main agent started, each kind with how many, read
        from the harness's own record: `{}` when it started none, None when the
        runner reads no record of it (I-091 S1)."""
        return None

    def largest_request(self, ctx: RunContext) -> int | None:
        """The input tokens of the main agent's largest model request, cached
        input included and its subagents' requests left out; None when its
        record holds no usage (I-091 S1)."""
        return None

    def install_package(self, ctx: RunContext, plugin: Path, servers: list[dict]) -> dict[str, str]:
        """Install the scenario's package, the plugin folder `plugin` (which brings
        `servers`), by the harness's own command, after setup (I-097, P25).

        Returns how its skills and its servers reached the harness: `package`
        (its own install), `configuration` (its own files, where its package
        cannot carry them), or `none`. The default installs nothing, as a
        harness with no package command can.
        """
        return {"skills": "none", "servers": "none"}

    def project_server_file(self, servers: list[dict]) -> tuple[str, str] | None:
        """The file, under the project, in which a project ships `servers` for this
        harness, and its text; None when it reads none (I-097, P26). The default
        is the shared `.mcp.json`, which Claude Code reads and koteli will (D47)."""
        return ".mcp.json", json.dumps(servers_json(servers), indent=2) + "\n"

    def list_servers(self, ctx: RunContext) -> list[str] | None:
        """The harness's own command listing its MCP servers, run in the project
        before any approval and with no model; None when it has none."""
        binary = getattr(self, "binary", "")
        return [binary, "mcp", "list"] if binary else None

    def list_project_servers(self, ctx: RunContext) -> tuple[str, str]:
        """List the harness's servers in the project, as a user opening it would,
        before any approval: what ran, and what it printed (I-097, P26)."""
        command = self.list_servers(ctx)
        if command is None:
            return "no command lists its servers", ""
        try:
            done = subprocess.run(
                command,
                cwd=ctx.project,
                env=ctx.env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=120,
                check=False,
            )
        except subprocess.TimeoutExpired as error:
            return "the listing timed out after 120 s", str(error.stdout or "") + str(error.stderr or "")
        return f"`{' '.join([Path(command[0]).name, *command[1:]])}` exited {done.returncode}", done.stdout + done.stderr

    def approve_project_servers(self, ctx: RunContext, servers: list[dict]) -> str | None:
        """Approve the project's `servers` as the harness's user would, and say
        how; None when the harness has no approval for them (I-097, P26)."""
        return None

    def teardown(self, ctx: RunContext) -> None:
        """Stop what setup started."""


def _setup_run(ctx: RunContext, command: list[str], log: str) -> None:
    """Run one setup command in the project, logged to `<log>.txt`; a failure is a SetupError."""
    try:
        done = subprocess.run(
            command,
            cwd=ctx.project,
            env=ctx.env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise SetupError(f"`{' '.join(command[:4])}` did not finish: {error}") from error
    with (ctx.logs / f"{log}.txt").open("a", encoding="utf-8") as file:
        file.write(f"$ {' '.join(command)}\n{done.stdout}{done.stderr}\n")
    if done.returncode != 0:
        raise SetupError(f"`{' '.join(command[:4])}` exited {done.returncode}; see {log}.txt")


def _copy_skills(plugin: Path, dest: Path) -> None:
    """The package's skills, as a user would copy them into the harness's own skill folder."""
    for skill in sorted((plugin / "skills").iterdir()):
        if skill.is_dir():
            shutil.copytree(skill, dest / skill.name, dirs_exist_ok=True)


def server_root(base_url: str) -> str:
    """The model server's root: its OpenAI-compatible URL without `/v1`."""
    root = base_url.rstrip("/")
    return root[: -len("/v1")] if root.endswith("/v1") else root


def _version_of(command: list[str], env: dict[str, str]) -> str:
    try:
        done = subprocess.run(
            command, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30, check=False
        )
    except (OSError, subprocess.TimeoutExpired):
        return "unknown"
    lines = (done.stdout or done.stderr).strip().splitlines()
    return lines[0] if lines else "unknown"


def _free_ports(count: int) -> list[int]:
    sockets = []
    try:
        for _ in range(count):
            sock = socket.socket()
            sock.bind(("127.0.0.1", 0))
            sockets.append(sock)
        return [sock.getsockname()[1] for sock in sockets]
    finally:
        for sock in sockets:
            sock.close()


def _endpoint_port(path: Path) -> int | None:
    """The port a daemon's endpoint record names, or None while there is none."""
    try:
        return int(json.loads(path.read_text())["port"])
    except (OSError, ValueError, KeyError, TypeError):
        return None


def stop_group(process: subprocess.Popen, grace_s: float = 20.0) -> None:
    """Stop a process started in its own session, and everything it started."""
    if process.poll() is not None:
        return
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        process.wait(timeout=grace_s)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()


def servers_json(servers: list[dict]) -> dict:
    """MCP servers in the shared `mcpServers` form (Claude Code's `.mcp.json`, pi)."""
    return {"mcpServers": {server["name"]: {"command": server["command"], "args": server["args"]} for server in servers}}


def mcp_servers_json(ctx: RunContext) -> dict:
    """The run's MCP servers in the shared `mcpServers` form (Claude Code, pi)."""
    return servers_json(ctx.mcp_servers)


def servers_toml(servers: list[dict]) -> str:
    """MCP servers as `[mcp_servers.<name>]` tables (koteli's and Codex's)."""
    return "".join(
        f"\n[mcp_servers.{server['name']}]\ncommand = {json.dumps(server['command'])}\nargs = {json.dumps(server['args'])}\n"
        for server in servers
    )


def _counted(names: list[str]) -> dict[str, int]:
    """Each name with how often it appears, most frequent first."""
    counts: dict[str, int] = {}
    for name in names:
        counts[name] = counts.get(name, 0) + 1
    return dict(sorted(counts.items(), key=lambda item: (-item[1], item[0])))


def _jsonl_tool_calls(folder: Path, pick) -> dict[str, int] | None:
    """The tool names `pick` finds in each record of the JSONL files under
    `folder`; None when it holds none."""
    files = sorted(folder.rglob("*.jsonl")) if folder.is_dir() else []
    if not files:
        return None
    names: list[str] = []
    for path in files:
        for line in path.read_text(errors="replace").splitlines():
            try:
                record = json.loads(line)
            except ValueError:
                continue
            if isinstance(record, dict):
                names.extend(pick(record))
    return _counted(names)


def _message_blocks(record: dict, kinds: tuple[str, ...]) -> list[str]:
    """The names of a message's content blocks of `kinds` (Claude Code, pi)."""
    message = record.get("message")
    if not isinstance(message, dict) or not isinstance(message.get("content"), list):
        return []
    return [
        str(block.get("name") or "?")
        for block in message["content"]
        if isinstance(block, dict) and block.get("type") in kinds
    ]


def _codex_calls(record: dict) -> list[str]:
    payload = record.get("payload")
    if isinstance(payload, dict) and payload.get("type") in ("function_call", "custom_tool_call", "local_shell_call"):
        return [str(payload.get("name") or payload.get("type"))]
    return []


def _codex_spawned(meta: dict) -> bool:
    """Whether a Codex rollout's `session_meta` is a spawned agent's: its
    `source` (or `thread_source`) names a parent thread or a subagent."""
    for key in ("source", "thread_source"):
        source = meta.get(key)
        if isinstance(source, dict) and any("agent" in str(name).lower() or "parent" in str(name).lower() for name in source):
            return True
        if isinstance(source, str) and ("subagent" in source.lower() or "spawn" in source.lower()):
            return True
    return False


def _codex_commands(records: list[dict]) -> list[str]:
    """The shell commands a Codex rollout ran, spaces collapsed."""
    commands = []
    for record in records:
        payload = record.get("payload")
        if isinstance(payload, dict) and payload.get("type") == "function_call" and payload.get("name") == "exec_command":
            command = _arguments(payload.get("arguments")).get("cmd")
            if isinstance(command, str):
                commands.append(" ".join(command.split()))
    return commands


def _codex_first_prompt(records: list[dict]) -> str:
    """The start of a Codex rollout's first user prompt, spaces collapsed:
    its first user message not wrapped in a tag, as `<environment_context>`."""
    for record in records:
        payload = record.get("payload")
        if not isinstance(payload, dict) or payload.get("type") != "message" or payload.get("role") != "user":
            continue
        for item in payload.get("content") or []:
            text = item.get("text") if isinstance(item, dict) else None
            if isinstance(text, str) and text.strip() and not text.lstrip().startswith("<"):
                return " ".join(text.split())[:80]
    return ""


def _claude_tool_uses(records) -> list[dict]:
    """Each `tool_use` block of Claude Code's records once. Claude Code 2.1
    also keeps each request's body as `api-request-blob` records, holding the
    conversation's earlier tool uses again (I-091 S1: P28's three `Agent`
    calls read as six), so a block's id counts once."""
    seen: set[str] = set()
    blocks: list[dict] = []
    for record in records:
        message = record.get("message")
        if not isinstance(message, dict) or not isinstance(message.get("content"), list):
            continue
        for block in message["content"]:
            if not isinstance(block, dict) or block.get("type") != "tool_use":
                continue
            key = block.get("id")
            if isinstance(key, str):
                if key in seen:
                    continue
                seen.add(key)
            blocks.append(block)
    return blocks


def _claude_request_size(usage: dict) -> int:
    """One request's input from a `/v1/messages` usage. Anthropic's API counts
    cached input apart from `input_tokens`; LM Studio counts it inside (I-091
    S1: `input_tokens` 17,478 with `cache_read_input_tokens` 16,904), so an
    input at least as large as the cached part already holds it."""
    sent = _number(usage.get("input_tokens"))
    cached = _number(usage.get("cache_read_input_tokens")) + _number(usage.get("cache_creation_input_tokens"))
    return sent if sent >= cached else sent + cached


def _records(path: Path) -> list[dict]:
    """The JSON objects of a JSONL file, a line that is not one skipped."""
    records = []
    for line in path.read_text(errors="replace").splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict):
            records.append(record)
    return records


def _arguments(value) -> dict:
    """A tool call's arguments, given as an object or as JSON text."""
    if isinstance(value, str):
        try:
            value = json.loads(value)
        except ValueError:
            return {}
    return value if isinstance(value, dict) else {}


def _kind(arguments: dict, keys: tuple[str, ...], default: str) -> str:
    """The subagent kind a spawn call named under the first of `keys` it has."""
    for key in keys:
        value = arguments.get(key)
        if isinstance(value, str) and value.strip():
            return value.strip()
    return default


def _number(value) -> int:
    try:
        return int(value or 0)
    except (TypeError, ValueError):
        return 0


def _sqlite_rows(database: Path, query: str) -> list[tuple] | None:
    """The rows `query` reads from `database`, opened read-only; None when
    the database or a table it names is missing."""
    if not database.is_file():
        return None
    try:
        connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
        try:
            return list(connection.execute(query))
        finally:
            connection.close()
    except sqlite3.Error:
        return None


# The tool by which each harness's main agent starts a subagent, as its own
# record names it (I-091 S1): Claude Code's `Agent` (`Task` before 2.1),
# opencode's and Kilo's `task` (opencode 2.4 also has `subagent`), and
# Codex's `spawn_agent`. koteli's are its delegation and, from I-091 S2, `agent`.
CLAUDE_SUBAGENT_TOOLS = ("Agent", "Task")
OPENCODE_SUBAGENT_TOOLS = ("task", "subagent")
# pi run for one prompt through a shell command: `pi -p` or `pi --print`.
PI_PRINT_RUN = re.compile(r"(?:^|[\s;&|(])pi\s+(?:[^\n;&|]*\s)?(?:-p|--print)\b")
CODEX_SUBAGENT_TOOLS = ("spawn_agent",)
KOTELI_SUBAGENT_TOOLS = ("agent", "run_coding_task")


class Koteli(Harness):
    """koteli: a scratch `kotelid` in the project, logged in to the model's server."""

    name = "koteli"

    def tool_calls(self, ctx: RunContext) -> dict[str, int] | None:
        # WHY the daemon's log: it logs each chat tool call once, when done.
        try:
            log = (ctx.logs / "kotelid.log").read_text(errors="replace")
        except OSError:
            return None
        return _counted(KOTELI_TOOL_CALL.findall(ANSI.sub("", log)))

    def transcripts(self, ctx: RunContext) -> list[Path]:
        # WHY the session records: they hold each tool result, a file read
        # included; the daemon's log names the tool only.
        return sorted(ctx.home.glob(".koteli/runtime/*/sessions/*.json"))

    def subagents(self, ctx: RunContext) -> dict[str, int] | None:
        # WHY by tool name: the log names the tool, not its arguments, and a
        # delegation's sub-tasks are its own business. A delegation the guard
        # refused started nothing, so it is its own kind (I-091 S1: a model
        # asked for agents delegated each one-file fix, and each was refused).
        try:
            log = ANSI.sub("", (ctx.logs / "kotelid.log").read_text(errors="replace"))
        except OSError:
            return None
        calls = _counted(KOTELI_TOOL_CALL.findall(log))
        refused = len(KOTELI_REFUSED_DELEGATION.findall(log))
        kinds = {name: calls[name] for name in KOTELI_SUBAGENT_TOOLS if calls.get(name)}
        if refused and kinds.get("run_coding_task"):
            started = kinds.pop("run_coding_task") - refused
            if started > 0:
                kinds["run_coding_task"] = started
            kinds["run_coding_task (refused)"] = refused
        # WHY by the start lines: one `change` call starts an agent per
        # part, as a reference's three `Agent` calls are three agents; a
        # call that logged no start was refused before any agent ran.
        agent_calls = kinds.pop("agent", 0)
        explorers = len(KOTELI_EXPLORER.findall(log))
        changes = [int(parts) for parts in KOTELI_CHANGE_AGENTS.findall(log)]
        if explorers:
            kinds["agent explore"] = explorers
        if changes:
            kinds["agent change"] = sum(changes)
        if agent_calls - explorers - len(changes) > 0:
            kinds["agent (refused)"] = agent_calls - explorers - len(changes)
        return kinds

    def largest_request(self, ctx: RunContext) -> int | None:
        # WHY every `chat model turn done`: only the chat agent logs it; a
        # delegated worker's calls never do.
        try:
            log = (ctx.logs / "kotelid.log").read_text(errors="replace")
        except OSError:
            return None
        calls = MODEL_CALL_TOKENS.findall(ANSI.sub("", log))
        return max(int(sent) for sent, *_ in calls) if calls else None
    PROVIDER = "lm-studio"

    def __init__(self, bin_dir: Path) -> None:
        self.cli = bin_dir / "koteli-cli"
        self.daemon_bin = bin_dir / "kotelid"
        self.daemon: subprocess.Popen | None = None

    def missing(self) -> str | None:
        absent = [str(path) for path in (self.cli, self.daemon_bin) if not path.is_file()]
        if absent:
            return f"no {', '.join(absent)}: build them with `cargo build -p kotelid -p koteli-cli`"
        return None

    def version(self, env: dict[str, str]) -> str:
        return _version_of([str(self.cli), "--version"], env)

    def install_package(self, ctx: RunContext, plugin: Path, servers: list[dict]) -> dict[str, str]:
        # WHY `--yes`: the runner answers the install's question as a user
        # who read the listed command lines would (I-097 S3).
        _setup_run(ctx, [str(self.cli), "extension", "add", "--yes", str(plugin)], "package")
        return {"skills": "package", "servers": "package"}

    def approve_project_servers(self, ctx: RunContext, servers: list[dict]) -> str | None:
        for server in servers:
            _setup_run(ctx, [str(self.cli), "mcp", "approve", server["name"]], "approval")
        return ", ".join(f"`koteli-cli mcp approve {server['name']}`" for server in servers)

    def write_mcp_servers(self, ctx: RunContext) -> None:
        """The run's MCP servers as `[mcp_servers.<name>]` in the scratch
        `~/.koteli/koteli.toml` (ADR-0021), before the daemon reads it."""
        if not ctx.mcp_servers:
            return
        config = ctx.home / ".koteli" / "koteli.toml"
        config.parent.mkdir(parents=True, exist_ok=True)
        with config.open("a", encoding="utf-8") as file:
            file.write(servers_toml(ctx.mcp_servers))

    def list_servers(self, ctx: RunContext) -> list[str] | None:
        return [str(self.cli), "mcp", "list"]

    def setup(self, ctx: RunContext) -> None:
        self.write_mcp_servers(ctx)
        self._start_daemon(ctx, "w")
        login = [str(self.cli), "login", self.PROVIDER, "--base-url", ctx.model.base_url]
        key = self.key()
        # WHY stdin: a key on a command line is visible to every process here.
        source = {"input": key + "\n"} if key else {"stdin": subprocess.DEVNULL}
        if key:
            login += ["--key", "-"]
        done = subprocess.run(login, cwd=ctx.project, env=ctx.env, capture_output=True, text=True, timeout=60, **source)
        (ctx.logs / "login.txt").write_text(done.stdout + done.stderr)
        if done.returncode != 0:
            raise SetupError(f"koteli-cli login exited {done.returncode}; see login.txt")

    def stop(self, ctx: RunContext) -> None:
        if self.daemon is not None:
            stop_group(self.daemon)
            self.daemon = None

    def write_calls(self, ctx: RunContext) -> int | None:
        # WHY the daemon's log: a turn's writes stay staged until it ends.
        try:
            log = (ctx.logs / "kotelid.log").read_text(errors="replace")
        except OSError:
            return 0
        return len(KOTELI_WRITE.findall(ANSI.sub("", log)))

    def restart(self, ctx: RunContext) -> None:
        # WHY: the other harnesses run each turn as a new process; a stopped
        # and restarted daemon leaves koteli only what it stored, as they have.
        if self.daemon is not None:
            stop_group(self.daemon)
            self.daemon = None
        self._start_daemon(ctx, "a")

    def _start_daemon(self, ctx: RunContext, log_mode: str) -> None:
        """Start the scratch daemon in the project and wait until the CLI reaches it."""
        port, http_port = _free_ports(2)
        log = (ctx.logs / "kotelid.log").open(log_mode)
        self.daemon = subprocess.Popen(
            [str(self.daemon_bin), "--port", str(port), "--http-port", str(http_port)],
            cwd=ctx.project,
            env=ctx.env,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        log.close()
        deadline = time.monotonic() + 60
        # WHY: until the scratch daemon records its endpoint, the CLI falls
        # back to the default port, where the user's own daemon may listen.
        endpoint = ctx.home / ".koteli" / "daemon.json"
        while _endpoint_port(endpoint) != port or not self._cli_ok(ctx, ["status"]):
            if self.daemon.poll() is not None or time.monotonic() > deadline:
                raise SetupError("kotelid did not start; see kotelid.log")
            time.sleep(0.25)

    def key(self) -> str | None:
        """The provider's key, piped to `login`; none for a local server."""
        return None

    def _cli_ok(self, ctx: RunContext, args: list[str]) -> bool:
        try:
            done = subprocess.run(
                [str(self.cli), *args],
                cwd=ctx.project,
                env=ctx.env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=10,
            )
        except subprocess.TimeoutExpired:
            return False
        return done.returncode == 0

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        if turn:
            # WHY chat: `ask` always opens a new session; a later turn is
            # sent to the first's with `chat --resume`, its prompt on stdin,
            # allowed what `ask --yes` allows. The session keeps its model.
            first = ctx.outputs[ctx.session_start]
            return [str(self.cli), "chat", "--resume", self._session(first, ctx), "--allow-destructive"]
        model = f"{self.PROVIDER}/{ctx.model.name}"
        return [str(self.cli), "ask", "--yes", "--output", "json", "--timeout", str(ctx.limit_s), "--model", model, prompt]

    def stdin(self, prompt: str, turn: int) -> str | None:
        return prompt + "\n" if turn else None

    def session_id(self, stdout: str) -> str | None:
        try:
            return str(json.loads(stdout)["session"])
        except (json.JSONDecodeError, KeyError, TypeError):
            return None

    def session_of(self, ctx: RunContext) -> str:
        return self._session(ctx.outputs[ctx.session_start], ctx)

    def resume(self, ctx: RunContext, prompt: str, session: str) -> list[str]:
        # The prompt on stdin, as `stdin` gives a later turn's.
        return [str(self.cli), "chat", "--resume", session, "--allow-destructive"]

    def fork(self, ctx: RunContext, prompt: str, session: str) -> list[str] | None:
        # WHY the chat: `/fork <request>` is how a user forks (I-094 S2); the
        # resumed chat goes on in the copy and sends the request there.
        return [str(self.cli), "chat", "--resume", session, "--allow-destructive"]

    def fork_stdin(self, prompt: str) -> str | None:
        return f"/fork {prompt}\n"

    def side_question(self, ctx: RunContext, question: str) -> tuple[list[str], str | None] | None:
        # WHY the daemon's list: the turn the question is asked beside has not
        # ended, so it printed no session yet; the run's one session is its
        # newest (I-094 S3, `/btw` typed into a resumed chat while it runs).
        session = self._session("", ctx)
        return [str(self.cli), "chat", "--resume", session], f"/btw {question}\n"

    def side_answer(self, stdout: str) -> str:
        return _side_answer(stdout)

    def stored_conversation(self, ctx: RunContext) -> str | None:
        # WHY the record: it is what every later turn of the session reads
        # (`sessions/<id>.json` under the project's runtime folder).
        try:
            session = self.session_of(ctx)
        except SetupError:
            return None
        records = sorted((ctx.home / ".koteli" / "runtime").glob(f"*/sessions/{session}.json"))
        if not records:
            return None
        try:
            record = json.loads(records[0].read_text())
        except (OSError, ValueError):
            return None
        return json.dumps(record.get("messages", []), ensure_ascii=False)

    def _session(self, first_turn: str, ctx: RunContext | None = None) -> str:
        try:
            return str(json.loads(first_turn)["session"])
        except (json.JSONDecodeError, KeyError, TypeError):
            pass
        # WHY the daemon's list: a first turn stopped before it ended (I-092)
        # printed no session; the run's one session is its newest.
        if ctx is not None:
            try:
                done = subprocess.run(
                    [str(self.cli), "session", "list", "--output", "json"],
                    cwd=ctx.project,
                    env=ctx.env,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
            except (OSError, subprocess.TimeoutExpired):
                done = None
            listed = [line for line in _json_lines(done.stdout if done else "") if line.get("session_id")]
            if listed:
                return str(max(listed, key=lambda line: str(line.get("updated_at", "")))["session_id"])
        raise SetupError("the first turn printed no session to resume, and the daemon lists none")

    def answer(self, stdout: str) -> str:
        try:
            return str(json.loads(stdout).get("reply", ""))
        except (json.JSONDecodeError, AttributeError):
            return _resumed_reply(stdout)

    def run_tokens(self, ctx: RunContext) -> int | None:
        # WHY the daemon's log: `ask` prints no usage; the daemon logs each
        # chat model call's input, output, and thinking tokens.
        try:
            log = (ctx.logs / "kotelid.log").read_text(errors="replace")
        except OSError:
            return None
        # WHY the agents' calls too: a reference's total holds its
        # subagents' work.
        plain = ANSI.sub("", log)
        calls = MODEL_CALL_TOKENS.findall(plain) + AGENT_CALL_TOKENS.findall(plain)
        return sum(int(tokens or 0) for call in calls for tokens in call) if calls else None

    def teardown(self, ctx: RunContext) -> None:
        if self.daemon is not None:
            stop_group(self.daemon)
            self.daemon = None


class KoteliKilo(Koteli):
    """koteli on the Kilo gateway, logged in with the user's own Kilo key.

    The key is read from the user's credentials and piped to `login`; the
    scratch home's copy is removed when the run ends, as the home is kept.
    """

    name = "koteli-kilo"
    PROVIDER = "kilo"

    def __init__(self, bin_dir: Path, credentials: Path | None = None) -> None:
        super().__init__(bin_dir)
        self.credentials = credentials or Path.home() / ".koteli" / "credentials.json"

    def missing(self) -> str | None:
        if self.key() is None:
            return f"no Kilo key in {self.credentials}: log in with `koteli-cli login kilo` first"
        return super().missing()

    def key(self) -> str | None:
        try:
            key = json.loads(self.credentials.read_text())["providers"][self.PROVIDER]["api_key"]
        except (OSError, ValueError, KeyError, TypeError):
            return None
        return key if isinstance(key, str) and key else None

    def teardown(self, ctx: RunContext) -> None:
        super().teardown(ctx)
        (ctx.home / ".koteli" / "credentials.json").unlink(missing_ok=True)


class Opencode(Harness):
    """opencode: `run` with a private server and the model as an OpenAI-compatible provider."""

    name = "opencode"
    # WHY these: 2.4.6 has no command that lists its skills, as Kilo's `debug
    # skill` does; its log watches `skill` and `skills` under its config folder
    # (2026-12-09), and a first run with `.claude/skills` loaded no skill.
    project_skills = ".opencode/skills"
    user_skills = ".config/opencode/skills"

    def tool_calls(self, ctx: RunContext) -> dict[str, int] | None:
        # WHY both keys: opencode names a tool part's tool `name`, Kilo `tool`.
        database = ctx.home / ".local" / "share" / self.binary / f"{self.binary}.db"
        if not database.is_file():
            return None
        try:
            connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
            try:
                tables = {row[0] for row in connection.execute("select name from sqlite_master where type='table'")}
                table = "session_part" if "session_part" in tables else "part"
                rows = [row[0] for row in connection.execute(f"select data from {table}")]
            finally:
                connection.close()
        except sqlite3.Error:
            return None
        names: list[str] = []
        for data in rows:
            try:
                part = json.loads(data)
            except (TypeError, ValueError):
                continue
            if isinstance(part, dict) and part.get("type") == "tool":
                names.append(str(part.get("tool") or part.get("name") or "?"))
        return _counted(names)

    def transcripts(self, ctx: RunContext) -> list[Path]:
        # WHY the write-ahead log too: recent pages may not be in the database yet.
        return sorted((ctx.home / ".local" / "share" / self.binary).glob(f"{self.binary}.db*"))

    def _database(self, ctx: RunContext) -> Path:
        return ctx.home / ".local" / "share" / self.binary / f"{self.binary}.db"

    def _tables(self, ctx: RunContext) -> tuple[str, str, str] | None:
        """The session, message, and part tables this database writes:
        opencode 2.4's `session_v2`, `session_message`, and `session_part`,
        or Kilo's `session`, `message`, and `part`."""
        rows = _sqlite_rows(self._database(ctx), "select name from sqlite_master where type='table'")
        if rows is None:
            return None
        names = {row[0] for row in rows}
        newer = ("session_v2", "session_message", "session_part")
        if all(name in names for name in newer):
            counted = _sqlite_rows(self._database(ctx), "select count(*) from session_message")
            if counted and counted[0][0]:
                return newer
        return ("session", "message", "part")

    def subagents(self, ctx: RunContext) -> dict[str, int] | None:
        tables = self._tables(ctx)
        if tables is None:
            return None
        sessions, _, parts = tables
        roots = self._root_sessions(ctx, sessions)
        rows = _sqlite_rows(self._database(ctx), f"select session_id, data from {parts}")
        if rows is None or roots is None:
            return None
        kinds: list[str] = []
        for session, data in rows:
            if session not in roots:
                continue
            try:
                part = json.loads(data)
            except (TypeError, ValueError):
                continue
            if not isinstance(part, dict) or part.get("type") != "tool":
                continue
            if str(part.get("tool") or part.get("name") or "") not in OPENCODE_SUBAGENT_TOOLS:
                continue
            state = part.get("state") if isinstance(part.get("state"), dict) else {}
            arguments = _arguments(state.get("input"))
            # WHY: a call naming `task_id` resumes an agent already started, and
            # one with no input starts none (Kilo on P28: six calls, three agents).
            if not arguments or arguments.get("task_id"):
                continue
            kinds.append(_kind(arguments, ("subagent_type", "agent"), "general"))
        counted = _counted(kinds)
        # WHY the child sessions too: each subagent runs in one, so a spawn
        # this did not recognise still shows as a kind not named.
        children = _sqlite_rows(self._database(ctx), f"select count(*) from {sessions} where parent_id is not null")
        missed = (children[0][0] if children else 0) - sum(counted.values())
        if missed > 0:
            counted["(unnamed)"] = missed
        return counted

    def _root_sessions(self, ctx: RunContext, table: str) -> set[str] | None:
        rows = _sqlite_rows(self._database(ctx), f"select id from {table} where parent_id is null")
        return None if rows is None else {row[0] for row in rows}

    def largest_request(self, ctx: RunContext) -> int | None:
        tables = self._tables(ctx)
        if tables is None:
            return None
        sessions, messages, _ = tables
        roots = self._root_sessions(ctx, sessions)
        rows = _sqlite_rows(self._database(ctx), f"select session_id, data from {messages}")
        if rows is None or roots is None:
            return None
        largest = None
        for session, data in rows:
            if session not in roots:
                continue
            try:
                message = json.loads(data)
            except (TypeError, ValueError):
                continue
            tokens = message.get("tokens") if isinstance(message, dict) else None
            if not isinstance(tokens, dict):
                continue
            cache = tokens.get("cache") if isinstance(tokens.get("cache"), dict) else {}
            sent = _number(tokens.get("input")) + _number(cache.get("read")) + _number(cache.get("write"))
            if sent:
                largest = max(largest or 0, sent)
        return largest
    binary = "opencode"
    PROVIDER = "parity"

    def missing(self) -> str | None:
        return None if shutil.which(self.binary) else f"`{self.binary}` is not on PATH"

    def version(self, env: dict[str, str]) -> str:
        return _version_of([self.binary, "--version"], env)

    SCHEMA = "https://opencode.ai/config.json"

    def config(self, model: Model) -> dict:
        return {
            "$schema": self.SCHEMA,
            "autoupdate": False,
            "share": "disabled",
            "provider": {
                self.PROVIDER: {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "Parity model",
                    "options": {"baseURL": model.base_url, "apiKey": "parity"},
                    "models": {
                        model.name: {
                            "name": model.name,
                            "tool_call": True,
                            "limit": {"context": model.context, "output": 8192},
                        }
                    },
                }
            },
        }

    def config_for(self, ctx: RunContext) -> dict:
        """The config with the run's MCP servers as local servers."""
        config = self.config(ctx.model)
        if ctx.mcp_servers:
            config["mcp"] = self.local_servers(ctx.mcp_servers)
        return config

    def local_servers(self, servers: list[dict]) -> dict:
        return {
            server["name"]: {"type": "local", "command": [server["command"], *server["args"]], "enabled": True}
            for server in servers
        }

    def install_package(self, ctx: RunContext, plugin: Path, servers: list[dict]) -> dict[str, str]:
        # WHY by configuration: its plugins are JavaScript modules run inside
        # it, which a folder of skills and servers is not (I-097 S1).
        _copy_skills(plugin, ctx.home / self.user_skills)
        ctx.mcp_servers = [*ctx.mcp_servers, *servers]
        self.setup(ctx)
        return {"skills": "configuration", "servers": "configuration"}

    # As `opencode mcp list` read it in a scratch project (2.4.6, 2026-12-12):
    # `.opencode/opencode.json`, not a root `opencode.json`.
    PROJECT_CONFIG = ".opencode/opencode.json"

    def project_server_file(self, servers: list[dict]) -> tuple[str, str] | None:
        config = {"$schema": self.SCHEMA, "mcp": self.local_servers(servers)}
        return self.PROJECT_CONFIG, json.dumps(config, indent=2) + "\n"

    def approve_project_servers(self, ctx: RunContext, servers: list[dict]) -> str | None:
        return "nothing: it reads them unasked"

    LISTED_NONE = "No MCP servers configured"

    def list_project_servers(self, ctx: RunContext) -> tuple[str, str]:
        # WHY its own server, asked until its servers are up: 2.4.6's `mcp
        # list` uses a shared background service on a fixed port, which
        # another home may hold, and answers "No MCP servers configured"
        # before the project's servers start; a second ask saw it connected
        # (2026-12-12). `--standalone` is always that first ask.
        port = _free_ports(1)[0]
        env = {**ctx.env, "OPENCODE_PASSWORD": "parity"}
        server = subprocess.Popen(
            [self.binary, "serve", "--port", str(port)],
            cwd=ctx.project,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        command = [self.binary, "mcp", "list", "--server", f"http://127.0.0.1:{port}"]
        output = ""
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                try:
                    socket.create_connection(("127.0.0.1", port), timeout=1).close()
                    break
                except OSError:
                    time.sleep(0.5)
            for _ in range(3):
                done = subprocess.run(
                    command,
                    cwd=ctx.project,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=60,
                    check=False,
                )
                output = done.stdout + done.stderr
                if self.LISTED_NONE not in output:
                    break
                time.sleep(2)
        finally:
            stop_group(server)
        return f"`{self.binary} mcp list` asked of its own `serve` until its servers were up", output

    def setup(self, ctx: RunContext) -> None:
        ctx.env.update(
            {
                "OPENCODE_CONFIG_CONTENT": json.dumps(self.config_for(ctx)),
                "OPENCODE_DISABLE_AUTOUPDATE": "1",
                "OPENCODE_DISABLE_MODELS_FETCH": "1",
                "OPENCODE_DISABLE_CLAUDE_CODE": "1",
            }
        )

    def _run(self, ctx: RunContext) -> list[str]:
        return [self.binary, "run", "--standalone", "--auto", "--format", "json", "-m", f"{self.PROVIDER}/{ctx.model.name}"]

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        command = self._run(ctx)
        if turn:
            command.append("--continue")
        return [*command, prompt]

    def session_id(self, stdout: str) -> str | None:
        for event in _json_lines(stdout):
            if isinstance(event.get("sessionID"), str):
                return event["sessionID"]
        return None

    def resume(self, ctx: RunContext, prompt: str, session: str) -> list[str]:
        return [*self._run(ctx), "--session", session, prompt]

    def fork(self, ctx: RunContext, prompt: str, session: str) -> list[str] | None:
        # `--fork`: "Fork the session before continuing" (2.4.6; Kilo 7.8.18 alike).
        return [*self._run(ctx), "--session", session, "--fork", prompt]

    def answer(self, stdout: str) -> str:
        texts = [event["part"]["text"] for event in _json_lines(stdout) if _is_text(event)]
        return texts[-1] if texts else ""

    def tokens(self, stdout: str) -> int | None:
        total = None
        for event in _json_lines(stdout):
            tokens = event.get("part", {}).get("tokens") if isinstance(event.get("part"), dict) else None
            if event.get("type") == "step_finish" and isinstance(tokens, dict):
                # WHY its thinking too: opencode counts it apart from its output.
                total = (total or 0) + sum(int(tokens.get(part, 0)) for part in ("input", "output", "reasoning"))
        return total


class Kilo(Opencode):
    """Kilo, an opencode fork: `run`, its provider in the scratch home's config file."""

    name = "kilo"
    binary = "kilo"
    # As `kilo debug skill` listed them in a scratch home (2026-12-09).
    project_skills = ".agents/skills"
    user_skills = ".agents/skills"
    SCHEMA = "https://app.kilo.ai/config.json"
    # As `kilo mcp list` read it in a scratch project (7.8.18, 2026-12-12): a
    # root `kilo.json` (or `opencode.json`), its server started unasked.
    PROJECT_CONFIG = "kilo.json"

    def setup(self, ctx: RunContext) -> None:
        # WHY a file: Kilo's environment overrides are not documented; its
        # config file sits under XDG_CONFIG_HOME, which the scratch home holds.
        folder = ctx.home / ".config" / "kilo"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "kilo.json").write_text(json.dumps(self.config_for(ctx), indent=2) + "\n")

    def _run(self, ctx: RunContext) -> list[str]:
        return [self.binary, "run", "--auto", "--format", "json", "-m", f"{self.PROVIDER}/{ctx.model.name}"]

    def list_project_servers(self, ctx: RunContext) -> tuple[str, str]:
        # WHY its plain listing: 7.8.18's `mcp list` starts and connects each
        # server before it prints (2026-12-12).
        return Harness.list_project_servers(self, ctx)


class ClaudeCode(Harness):
    """Claude Code: `-p` on the server's Anthropic-compatible `/v1/messages`."""

    name = "claude-code"
    project_skills = ".claude/skills"
    user_skills = ".claude/skills"  # its scratch `CLAUDE_CONFIG_DIR` is `~/.claude`

    def tool_calls(self, ctx: RunContext) -> dict[str, int] | None:
        files = self.transcripts(ctx)
        if not files:
            return None
        return _counted([str(block.get("name") or "?") for block in _claude_tool_uses(r for path in files for r in _records(path))])

    def transcripts(self, ctx: RunContext) -> list[Path]:
        return sorted((ctx.home / ".claude" / "projects").rglob("*.jsonl"))

    def _main_records(self, ctx: RunContext) -> list[dict] | None:
        # WHY both: Claude Code 2.1 keeps a subagent's conversation in
        # `<session>/subagents/agent-*.jsonl`, where its request records carry
        # no `isSidechain` (I-091 S1); an older one kept it in the session's
        # own file, each record marked `isSidechain`.
        files = [path for path in self.transcripts(ctx) if "subagents" not in path.parts]
        if not files:
            return None
        return [record for path in files for record in _records(path) if not record.get("isSidechain")]

    def subagents(self, ctx: RunContext) -> dict[str, int] | None:
        records = self._main_records(ctx)
        if records is None:
            return None
        return _counted(
            [
                _kind(_arguments(block.get("input")), ("subagent_type",), "general-purpose")
                for block in _claude_tool_uses(records)
                if block.get("name") in CLAUDE_SUBAGENT_TOOLS
            ]
        )

    def largest_request(self, ctx: RunContext) -> int | None:
        records = self._main_records(ctx)
        if records is None:
            return None
        sizes = [
            _claude_request_size(record["message"]["usage"])
            for record in records
            if isinstance(record.get("message"), dict) and isinstance(record["message"].get("usage"), dict)
        ]
        sizes = [size for size in sizes if size]
        return max(sizes) if sizes else None
    binary = "claude"

    def missing(self) -> str | None:
        return None if shutil.which(self.binary) else f"`{self.binary}` is not on PATH"

    def version(self, env: dict[str, str]) -> str:
        return _version_of([self.binary, "--version"], env)

    def setup(self, ctx: RunContext) -> None:
        name = ctx.model.name
        ctx.env.update(
            {
                "CLAUDE_CONFIG_DIR": str(ctx.home / ".claude"),
                "ANTHROPIC_BASE_URL": server_root(ctx.model.base_url),
                "ANTHROPIC_AUTH_TOKEN": "parity",
                # Every model it would pick, background ones included, is this one.
                "ANTHROPIC_MODEL": name,
                "ANTHROPIC_DEFAULT_OPUS_MODEL": name,
                "ANTHROPIC_DEFAULT_SONNET_MODEL": name,
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": name,
                "ANTHROPIC_SMALL_FAST_MODEL": name,
                "CLAUDE_CODE_SUBAGENT_MODEL": name,
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": str(ctx.model.context),
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
                "DISABLE_TELEMETRY": "1",
                "DISABLE_ERROR_REPORTING": "1",
                "DISABLE_AUTOUPDATER": "1",
                "DISABLE_BUG_COMMAND": "1",
            }
        )

    def install_package(self, ctx: RunContext, plugin: Path, servers: list[dict]) -> dict[str, str]:
        _setup_run(ctx, [self.binary, "plugin", "marketplace", "add", str(plugin.parent)], "package")
        _setup_run(ctx, [self.binary, "plugin", "install", f"{plugin.name}@{PACKAGE_MARKETPLACE}"], "package")
        return {"skills": "package", "servers": "package"}

    def approve_project_servers(self, ctx: RunContext, servers: list[dict]) -> str | None:
        # WHY the user's settings: what `claude mcp list` then reads as
        # approved in place of "Pending approval" (2.1.345, 2026-12-12).
        settings = ctx.home / ".claude" / "settings.json"
        current = json.loads(settings.read_text()) if settings.is_file() else {}
        current["enabledMcpjsonServers"] = [server["name"] for server in servers]
        settings.parent.mkdir(parents=True, exist_ok=True)
        settings.write_text(json.dumps(current, indent=2) + "\n")
        return "`enabledMcpjsonServers` in its settings"

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        command = self._print(ctx)
        if turn:
            command.append("--continue")
        return [*command, prompt]

    def session_id(self, stdout: str) -> str | None:
        for event in reversed(_json_lines(stdout)):
            if event.get("type") == "result" and isinstance(event.get("session_id"), str):
                return event["session_id"]
        return None

    def resume(self, ctx: RunContext, prompt: str, session: str) -> list[str]:
        return [*self._print(ctx), "--resume", session, prompt]

    def fork(self, ctx: RunContext, prompt: str, session: str) -> list[str] | None:
        # `--fork-session`: "When resuming, create a new session ID instead of reusing the original".
        return [*self._print(ctx), "--resume", session, "--fork-session", prompt]

    def _print(self, ctx: RunContext) -> list[str]:
        command = [self.binary, "-p", "--output-format", "json", "--dangerously-skip-permissions"]
        if ctx.mcp_servers:
            # WHY a file named on each turn: its user-scope servers live in a
            # file `claude mcp add` writes; `--mcp-config` is the documented flag.
            config = ctx.home / "parity-mcp.json"
            config.write_text(json.dumps(mcp_servers_json(ctx), indent=2) + "\n")
            command += ["--mcp-config", str(config)]
        return [*command, "--model", ctx.model.name]

    def answer(self, stdout: str) -> str:
        results = [event for event in _json_lines(stdout) if event.get("type") == "result"]
        return str(results[-1].get("result") or "") if results else ""

    def tokens(self, stdout: str) -> int | None:
        results = [event for event in _json_lines(stdout) if isinstance(event.get("usage"), dict)]
        if not results:
            return None
        usage = results[-1]["usage"]
        keys = ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens")
        return sum(int(usage.get(key) or 0) for key in keys)


class Codex(Harness):
    """Codex: `exec`, the server as a Responses provider in a scratch `CODEX_HOME`."""

    name = "codex"
    project_skills = ".agents/skills"
    user_skills = ".codex/skills"  # `$CODEX_HOME/skills`, its scratch `CODEX_HOME` being `~/.codex`

    def tool_calls(self, ctx: RunContext) -> dict[str, int] | None:
        return _jsonl_tool_calls(ctx.home / ".codex" / "sessions", _codex_calls)

    def transcripts(self, ctx: RunContext) -> list[Path]:
        return sorted((ctx.home / ".codex" / "sessions").rglob("*.jsonl"))

    def _rollouts(self, ctx: RunContext) -> list[tuple[list[dict], str]] | None:
        """Each rollout and who started it: `user`; `spawned`, its
        `session_meta` naming the thread that spawned it; or `shell`, its first
        prompt one that a command in another rollout passed on. Codex 0.174,
        asked on P28 for agents and offered no `spawn_agent`, ran
        `codex exec "<prompt>"` once a fix (I-091 S1)."""
        files = self.transcripts(ctx)
        if not files:
            return None
        rollouts = [_records(path) for path in files]
        commands = [_codex_commands(records) for records in rollouts]
        started = []
        for index, records in enumerate(rollouts):
            meta = next((r.get("payload") for r in records if r.get("type") == "session_meta"), None)
            prompt = _codex_first_prompt(records)
            others = (command for other, own in enumerate(commands) if other != index for command in own)
            if isinstance(meta, dict) and _codex_spawned(meta):
                started.append((records, "spawned"))
            elif prompt and any(prompt in command for command in others):
                started.append((records, "shell"))
            else:
                started.append((records, "user"))
        return started

    def _main_rollouts(self, ctx: RunContext) -> list[list[dict]] | None:
        rollouts = self._rollouts(ctx)
        return None if rollouts is None else [records for records, by in rollouts if by == "user"]

    def subagents(self, ctx: RunContext) -> dict[str, int] | None:
        rollouts = self._rollouts(ctx)
        if rollouts is None:
            return None
        kinds: list[str] = ["codex exec (shell)" for _, by in rollouts if by == "shell"]
        for records, by in rollouts:
            if by != "user":
                continue
            for record in records:
                payload = record.get("payload")
                if not isinstance(payload, dict) or payload.get("type") not in ("function_call", "custom_tool_call"):
                    continue
                if payload.get("name") in CODEX_SUBAGENT_TOOLS:
                    arguments = _arguments(payload.get("arguments") or payload.get("input"))
                    kinds.append(_kind(arguments, ("agent_type", "role", "agent"), "default"))
        return _counted(kinds)

    def largest_request(self, ctx: RunContext) -> int | None:
        rollouts = self._main_rollouts(ctx)
        if rollouts is None:
            return None
        sizes = []
        for records in rollouts:
            for record in records:
                payload = record.get("payload")
                if not isinstance(payload, dict) or payload.get("type") != "token_count":
                    continue
                info = payload.get("info") if isinstance(payload.get("info"), dict) else {}
                last = info.get("last_token_usage") if isinstance(info.get("last_token_usage"), dict) else {}
                # WHY input alone: the Responses API counts cached input inside it.
                sizes.append(_number(last.get("input_tokens")))
        sizes = [size for size in sizes if size]
        return max(sizes) if sizes else None
    binary = "codex"
    PROVIDER = "parity"
    FLAGS = ["--json", "--skip-git-repo-check", "--dangerously-bypass-approvals-and-sandbox"]

    def missing(self) -> str | None:
        return None if shutil.which(self.binary) else f"`{self.binary}` is not on PATH"

    def version(self, env: dict[str, str]) -> str:
        return _version_of([self.binary, "--version"], env)

    def config(self, model: Model) -> str:
        # WHY a provider, not `--oss`: Codex's LM Studio integration drives a
        # local `lms` to load models; a provider only points at the server.
        return "\n".join(
            [
                f"model = {json.dumps(model.name)}",
                f"model_provider = {json.dumps(self.PROVIDER)}",
                f"model_context_window = {model.context}",
                "check_for_update_on_startup = false",
                "",
                f"[model_providers.{self.PROVIDER}]",
                'name = "Parity model"',
                f"base_url = {json.dumps(model.base_url)}",
                'wire_api = "responses"',
                "",
                "[analytics]",
                "enabled = false",
                "",
                "[feedback]",
                "enabled = false",
                "",
            ]
        )

    def setup(self, ctx: RunContext) -> None:
        codex_home = ctx.home / ".codex"
        codex_home.mkdir(parents=True, exist_ok=True)
        (codex_home / "config.toml").write_text(self.config(ctx.model) + servers_toml(ctx.mcp_servers))
        ctx.env["CODEX_HOME"] = str(codex_home)

    def install_package(self, ctx: RunContext, plugin: Path, servers: list[dict]) -> dict[str, str]:
        # WHY Claude Code's folder: 0.174.0 reads `.claude-plugin/plugin.json`
        # and `.claude-plugin/marketplace.json` beside its own `.codex-plugin`.
        _setup_run(ctx, [self.binary, "plugin", "marketplace", "add", str(plugin.parent)], "package")
        _setup_run(ctx, [self.binary, "plugin", "add", f"{plugin.name}@{PACKAGE_MARKETPLACE}"], "package")
        return {"skills": "package", "servers": "package"}

    def project_server_file(self, servers: list[dict]) -> tuple[str, str] | None:
        return ".codex/config.toml", servers_toml(servers).lstrip("\n")

    def approve_project_servers(self, ctx: RunContext, servers: list[dict]) -> str | None:
        # WHY trust: 0.174.0 reads a project's `.codex/config.toml` only in a
        # project its user trusted (`codex mcp list`, 2026-12-12).
        with (ctx.home / ".codex" / "config.toml").open("a", encoding="utf-8") as file:
            file.write(f"\n[projects.{json.dumps(str(ctx.project.resolve()))}]\ntrust_level = \"trusted\"\n")
        return "the project trusted (`trust_level`)"

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        if turn:
            return [self.binary, "exec", "resume", "--last", *self.FLAGS, prompt]
        return [self.binary, "exec", *self.FLAGS, prompt]

    def session_id(self, stdout: str) -> str | None:
        for event in _json_lines(stdout):
            if event.get("type") == "thread.started" and isinstance(event.get("thread_id"), str):
                return event["thread_id"]
        return None

    def resume(self, ctx: RunContext, prompt: str, session: str) -> list[str]:
        return [self.binary, "exec", "resume", session, *self.FLAGS, prompt]

    def fork(self, ctx: RunContext, prompt: str, session: str) -> list[str] | None:
        # `exec fork <SESSION_ID> [PROMPT]`: "Fork a previous session by id into a new session".
        return [self.binary, "exec", "fork", session, *self.FLAGS, prompt]

    def answer(self, stdout: str) -> str:
        texts = [
            str(event["item"].get("text", ""))
            for event in _json_lines(stdout)
            if event.get("type") == "item.completed"
            and isinstance(event.get("item"), dict)
            and event["item"].get("type") == "agent_message"
        ]
        return texts[-1] if texts else ""

    def tokens(self, stdout: str) -> int | None:
        total = None
        for event in _json_lines(stdout):
            usage = event.get("usage")
            if event.get("type") == "turn.completed" and isinstance(usage, dict):
                total = (total or 0) + int(usage.get("input_tokens") or 0) + int(usage.get("output_tokens") or 0)
        return total


class Pi(Harness):
    """pi: `-p --mode json`, the server as a custom provider in its `models.json`."""

    name = "pi"

    def transcripts(self, ctx: RunContext) -> list[Path]:
        return sorted((ctx.home / ".pi" / "agent" / "sessions").rglob("*.jsonl"))

    def tool_calls(self, ctx: RunContext) -> dict[str, int] | None:
        return _jsonl_tool_calls(
            ctx.home / ".pi" / "agent" / "sessions", lambda r: _message_blocks(r, ("toolCall", "tool_use"))
        )

    def subagents(self, ctx: RunContext) -> dict[str, int] | None:
        # WHY its shell: pi 1.8 has no subagent tool, and the runner installs
        # no extension that adds one. Asked on P28 for an agent per fix, its
        # model ran `pi -p --no-session "<prompt>" &` three times in one
        # `bash` call (I-091 S1), and such a run keeps no session to count.
        files = self.transcripts(ctx)
        if not files:
            return None
        started = 0
        for path in files:
            for record in _records(path):
                message = record.get("message")
                if not isinstance(message, dict) or not isinstance(message.get("content"), list):
                    continue
                for block in message["content"]:
                    if isinstance(block, dict) and block.get("type") == "toolCall" and block.get("name") == "bash":
                        command = _arguments(block.get("arguments")).get("command")
                        started += len(PI_PRINT_RUN.findall(command)) if isinstance(command, str) else 0
        return {"pi -p (shell)": started} if started else {}

    def largest_request(self, ctx: RunContext) -> int | None:
        sizes = []
        for path in self.transcripts(ctx):
            for record in _records(path):
                message = record.get("message")
                usage = message.get("usage") if isinstance(message, dict) else None
                if isinstance(usage, dict):
                    sizes.append(sum(_number(usage.get(key)) for key in ("input", "cacheRead", "cacheWrite")))
        sizes = [size for size in sizes if size]
        return max(sizes) if sizes else None
    binary = "pi"
    PROVIDER = "parity"

    def missing(self) -> str | None:
        return None if shutil.which(self.binary) else f"`{self.binary}` is not on PATH"

    def version(self, env: dict[str, str]) -> str:
        return _version_of([self.binary, "--version"], env)

    def models(self, model: Model) -> dict:
        return {
            "providers": {
                self.PROVIDER: {
                    "baseUrl": model.base_url,
                    "api": "openai-completions",
                    "apiKey": "parity",
                    "models": [{"id": model.name, "contextWindow": model.context, "maxTokens": 8192}],
                }
            }
        }

    def setup(self, ctx: RunContext) -> None:
        agent_dir = ctx.home / ".pi" / "agent"
        agent_dir.mkdir(parents=True, exist_ok=True)
        (agent_dir / "models.json").write_text(json.dumps(self.models(ctx.model), indent=2) + "\n")
        if ctx.mcp_servers:
            (agent_dir / "mcp.json").write_text(json.dumps(mcp_servers_json(ctx), indent=2) + "\n")
        ctx.env.update({"PI_CODING_AGENT_DIR": str(agent_dir), "PI_OFFLINE": "1", "PI_SKIP_VERSION_CHECK": "1"})

    def install_package(self, ctx: RunContext, plugin: Path, servers: list[dict]) -> dict[str, str]:
        # WHY its servers by configuration: a pi package carries extensions,
        # skills, prompts, and themes; its servers live in `mcp.json` (1.8.0).
        _setup_run(ctx, [self.binary, "install", str(plugin)], "package")
        ctx.mcp_servers = [*ctx.mcp_servers, *servers]
        self.setup(ctx)
        return {"skills": "package", "servers": "configuration"}

    def project_server_file(self, servers: list[dict]) -> tuple[str, str] | None:
        return ".pi/mcp.json", json.dumps(servers_json(servers), indent=2) + "\n"

    def approve_project_servers(self, ctx: RunContext, servers: list[dict]) -> str | None:
        # WHY a flag: `--approve` "trusts project-local configuration and
        # resources for this process", and a print run has no trust prompt.
        ctx.approved = True
        return "`--approve` on each turn"

    def _print(self, ctx: RunContext) -> list[str]:
        command = [self.binary, "-p", "--mode", "json", "--model", f"{self.PROVIDER}/{ctx.model.name}"]
        return [*command, "--approve"] if ctx.approved else command

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        command = self._print(ctx)
        if turn:
            command.append("--continue")
        return [*command, prompt]

    def session_id(self, stdout: str) -> str | None:
        for event in _json_lines(stdout):
            if event.get("type") == "session" and isinstance(event.get("id"), str):
                return event["id"]
        return None

    def resume(self, ctx: RunContext, prompt: str, session: str) -> list[str]:
        return [*self._print(ctx), "--session", session, prompt]

    def fork(self, ctx: RunContext, prompt: str, session: str) -> list[str] | None:
        # `--fork <path|id>`: "Fork a session ... into a new session in the current directory".
        return [*self._print(ctx), "--fork", session, prompt]

    @staticmethod
    def _assistant_messages(stdout: str) -> list[dict]:
        return [
            event["message"]
            for event in _json_lines(stdout)
            if event.get("type") == "message_end"
            and isinstance(event.get("message"), dict)
            and event["message"].get("role") == "assistant"
        ]

    def answer(self, stdout: str) -> str:
        for message in reversed(self._assistant_messages(stdout)):
            content = message.get("content")
            texts = [block.get("text", "") for block in content if isinstance(block, dict) and block.get("type") == "text"] if isinstance(content, list) else []
            text = "".join(texts).strip()
            if text:
                return text
        return ""

    def tokens(self, stdout: str) -> int | None:
        usages = [message["usage"] for message in self._assistant_messages(stdout) if isinstance(message.get("usage"), dict)]
        if not usages:
            return None
        return sum(int(usage.get("totalTokens") or 0) for usage in usages)

    def run_tokens(self, ctx: RunContext) -> int | None:
        # WHY its sessions: asked for agents, its model starts `pi --print` in
        # its shell (`subagents`), and no turn prints what those spend; a
        # reference's total holds its subagents' work (I-103 S16). An agent
        # started with `--no-session` leaves nothing to count.
        counted: dict = {}
        for path in self.transcripts(ctx):
            for record in _records(path):
                message = record.get("message")
                if not isinstance(message, dict) or message.get("role") != "assistant" or not isinstance(message.get("usage"), dict):
                    continue
                # WHY by id: a fork's session starts with a copy of its
                # source's messages, each sent once.
                counted[record.get("id") or (path, len(counted))] = int(message["usage"].get("totalTokens") or 0)
        return sum(counted.values()) if counted else super().run_tokens(ctx)


def _resumed_reply(transcript: str) -> str:
    """The reply of the last turn a `koteli-cli chat --resume` transcript shows.

    The reply follows the last `> ` input prompt before the turn's `● done`
    row; its thinking rows (`◆ thinking`) and tool rows (`✓`, `✗`) are left out.
    """
    lines = transcript.splitlines()
    done = [index for index, line in enumerate(lines) if line.lstrip().startswith("● done")]
    if not done:
        return transcript.strip()
    prompts = [index for index, line in enumerate(lines[: done[-1]]) if line.startswith("> ")]
    if not prompts:
        return "\n".join(lines[: done[-1]]).strip()
    body = lines[prompts[-1] : done[-1]]
    body[0] = body[0][2:]
    reply = [line for line in body if not line.startswith(("◆ thinking", "✓ ", "✗ "))]
    return "\n".join(reply).strip()


def _side_answer(transcript: str) -> str:
    """The answer under the last `btw › ` row of a `koteli-cli chat`
    transcript: the indented lines that follow it."""
    lines = ANSI.sub("", transcript).splitlines()
    rows = [index for index, line in enumerate(lines) if line.startswith("btw › ")]
    if not rows:
        return ""
    answer = []
    for line in lines[rows[-1] + 1 :]:
        if not line.startswith("  "):
            break
        answer.append(line[2:])
    return "\n".join(answer).strip()


def _json_lines(text: str) -> list[dict]:
    events = []
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            value = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict):
            events.append(value)
    return events


def _is_text(event: dict) -> bool:
    part = event.get("part")
    return event.get("type") == "text" and isinstance(part, dict) and isinstance(part.get("text"), str)


def all_harnesses(koteli_bin: Path) -> dict[str, Harness]:
    harnesses = (Koteli(koteli_bin), KoteliKilo(koteli_bin), Opencode(), ClaudeCode(), Codex(), Pi(), Kilo())
    return {harness.name: harness for harness in harnesses}
