"""One adapter per coding harness: how it is pointed at the model and run.

Each adapter runs the harness non-interactively in a project, in a scratch
home the runner made, with the harness's own approval of every action. It
reads the final answer, and the harness's own token count where it reports
one, from what the harness printed.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import socket
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path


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


class Harness:
    name = ""

    def missing(self) -> str | None:
        """Why the harness cannot run here, or None."""
        return None

    def version(self) -> str:
        return ""

    def setup(self, ctx: RunContext) -> None:
        """Prepare the scratch home (config, a daemon) before the first turn."""

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        raise NotImplementedError

    def answer(self, stdout: str) -> str:
        return stdout.strip()

    def tokens(self, stdout: str) -> int | None:
        return None

    def teardown(self, ctx: RunContext) -> None:
        """Stop what setup started."""


def _version_of(command: list[str]) -> str:
    try:
        done = subprocess.run(command, capture_output=True, text=True, timeout=30, check=False)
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


class Koteli(Harness):
    """koteli: a scratch `kotelid` in the project, logged in to the model's server."""

    name = "koteli"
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

    def version(self) -> str:
        return _version_of([str(self.cli), "--version"])

    def setup(self, ctx: RunContext) -> None:
        port, http_port = _free_ports(2)
        log = (ctx.logs / "kotelid.log").open("w")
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
        login = [str(self.cli), "login", self.PROVIDER, "--base-url", ctx.model.base_url]
        done = subprocess.run(
            login, cwd=ctx.project, env=ctx.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60
        )
        (ctx.logs / "login.txt").write_text(done.stdout + done.stderr)
        if done.returncode != 0:
            raise SetupError(f"koteli-cli login exited {done.returncode}; see login.txt")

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
        model = f"{self.PROVIDER}/{ctx.model.name}"
        return [str(self.cli), "ask", "--yes", "--output", "json", "--timeout", str(ctx.limit_s), "--model", model, prompt]

    def answer(self, stdout: str) -> str:
        try:
            return str(json.loads(stdout).get("reply", ""))
        except (json.JSONDecodeError, AttributeError):
            return stdout.strip()

    def teardown(self, ctx: RunContext) -> None:
        if self.daemon is not None:
            stop_group(self.daemon)
            self.daemon = None


class Opencode(Harness):
    """opencode: `run` with a private server and the model as an OpenAI-compatible provider."""

    name = "opencode"
    binary = "opencode"
    PROVIDER = "parity"

    def missing(self) -> str | None:
        return None if shutil.which(self.binary) else f"`{self.binary}` is not on PATH"

    def version(self) -> str:
        return _version_of([self.binary, "--version"])

    def config(self, model: Model) -> dict:
        return {
            "$schema": "https://opencode.ai/config.json",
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

    def setup(self, ctx: RunContext) -> None:
        ctx.env.update(
            {
                "OPENCODE_CONFIG_CONTENT": json.dumps(self.config(ctx.model)),
                "OPENCODE_DISABLE_AUTOUPDATE": "1",
                "OPENCODE_DISABLE_MODELS_FETCH": "1",
                "OPENCODE_DISABLE_CLAUDE_CODE": "1",
            }
        )

    def command(self, ctx: RunContext, prompt: str, turn: int) -> list[str]:
        command = [self.binary, "run", "--standalone", "--auto", "--format", "json"]
        command += ["-m", f"{self.PROVIDER}/{ctx.model.name}"]
        if turn:
            command.append("--continue")
        return [*command, prompt]

    def answer(self, stdout: str) -> str:
        texts = [event["part"]["text"] for event in _json_lines(stdout) if _is_text(event)]
        return texts[-1] if texts else ""

    def tokens(self, stdout: str) -> int | None:
        total = None
        for event in _json_lines(stdout):
            tokens = event.get("part", {}).get("tokens") if isinstance(event.get("part"), dict) else None
            if event.get("type") == "step_finish" and isinstance(tokens, dict):
                total = (total or 0) + int(tokens.get("input", 0)) + int(tokens.get("output", 0))
        return total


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
    return {harness.name: harness for harness in (Koteli(koteli_bin), Opencode())}
