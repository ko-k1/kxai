"""Kill a client mid-turn and follow the turn from `chat --resume` to its end.

Usage: python3 reattach.py <repo> <bin dir> <out dir> [--provider kilo|lm-studio]
                           [--model <provider>/<model>] [--scenario P25] [--kill-after 20]

In a fresh scratch home under <out dir> (which must not exist), with its own
`kotelid` from <bin dir>: lay out the parity scenario's project, install its
package with `koteli-cli extension add --yes` when it has one, log in (the
Kilo key piped from the user's credentials, never on a command line), start
`koteli-cli ask --yes` with the scenario's first turn in its own process
group, SIGKILL it after --kill-after seconds, take the session from
`session list`, and drive `koteli-cli chat --resume <id>` in a pty until its
output shows the turn's `done ·`, `failed ·`, or `stopped ·` line. Prints how
long the turn ran after the re-attach, the chat's exit code, termios after
exit, the screen's last lines, the session and task lists, the server calls
and skills read; keeps `resume.txt` and `kotelid.log` in <out dir>. The daemon
is stopped and the scratch key removed whatever happens.
"""
import argparse
import fcntl
import json
import os
import re
import select
import signal
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path

PROVIDERS = {
    "kilo": ("https://api.kilo.ai/api/gateway", "kilo/nvidia/nemotron-3.5-super-vl:free"),
    "lm-studio": (None, "lm-studio/unsloth/qwen4-35b-a3b"),
}

parser = argparse.ArgumentParser()
parser.add_argument("repo", type=Path)
parser.add_argument("bin_dir", type=Path)
parser.add_argument("out", type=Path)
parser.add_argument("--provider", choices=sorted(PROVIDERS), default="kilo")
parser.add_argument("--model", help="provider/model (default: the provider's usual one)")
parser.add_argument("--scenario", default="P25", help="the parity scenario whose project and first turn are used")
parser.add_argument("--kill-after", type=float, default=20.0, help="seconds before the client is killed")
args = parser.parse_args()

sys.path.insert(0, str(args.repo / "scripts" / "parity"))
import harnesses  # noqa: E402
import run  # noqa: E402

base_url = PROVIDERS[args.provider][0] or run.DEFAULT_BASE_URL
model = args.model or PROVIDERS[args.provider][1]
cli, daemon_bin = args.bin_dir / "koteli-cli", args.bin_dir / "kotelid"
out = args.out
out.mkdir(parents=True, exist_ok=False)
home = out / "home"
run.make_home(home)
folder, scenario = run.load_scenarios([args.scenario])[0]
project = out / "project"
run.prepare_project(folder, scenario, project)
env = run.scratch_env(home)
env["TERM"] = "xterm-256color"
env.pop("RUST_LOG", None)


def cli_run(command, **kwargs):
    done = subprocess.run(
        [str(cli), *command], cwd=project, env=env, capture_output=True, text=True, timeout=120, **kwargs
    )
    print(f"$ koteli-cli {' '.join(command)}  -> exit {done.returncode}\n{done.stdout}{done.stderr}", flush=True)
    return done


port, http_port = harnesses._free_ports(2)
daemon = subprocess.Popen(
    [str(daemon_bin), "--port", str(port), "--http-port", str(http_port)],
    cwd=project,
    env=env,
    stdin=subprocess.DEVNULL,
    stdout=(out / "kotelid.log").open("w"),
    stderr=subprocess.STDOUT,
    start_new_session=True,
)
try:
    # WHY the record first: until it names this port, discovery would reach
    # the user's own daemon on the default port.
    deadline = time.time() + 60
    while not any(
        re.search(rf'"port":\s*{port}\b', record.read_text()) for record in (home / ".koteli").rglob("daemon.json")
    ):
        if time.time() > deadline:
            raise SystemExit("the scratch daemon never wrote its record")
        time.sleep(0.5)
    login = ["login", args.provider, "--base-url", base_url]
    if args.provider == "kilo":
        key = json.loads((run.real_home() / ".koteli" / "credentials.json").read_text())["providers"]["kilo"]["api_key"]
        cli_run(login + ["--key", "-"], input=key + "\n")
        del key
    else:
        cli_run(login, stdin=subprocess.DEVNULL)
    if scenario.get("package"):
        cli_run(["extension", "add", "--yes", str(run.build_package(folder, scenario, out))])

    ask = subprocess.Popen(
        [str(cli), "ask", "--yes", "--timeout", "3600", "--model", model, scenario["turns"][0]],
        cwd=project,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=(out / "ask.out").open("w"),
        stderr=(out / "ask.err").open("w"),
        start_new_session=True,
    )
    time.sleep(args.kill_after)
    killed_at = time.time()
    os.killpg(ask.pid, signal.SIGKILL)
    ask.wait()
    listed = cli_run(["--output", "json", "session", "list"])
    sessions = [json.loads(line) for line in listed.stdout.splitlines() if line.strip()]
    if not sessions or sessions[0].get("last_outcome") != "running":
        print("the turn was not running when the client was killed: lower --kill-after, or pick a longer turn")
    session = sessions[0]["session_id"]

    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
    chat = subprocess.Popen(
        [str(cli), "chat", "--resume", session],
        cwd=project,
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        start_new_session=True,
        preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0),
    )
    raw = bytearray()

    def pump(seconds):
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([master], [], [], 0.1)
            if ready:
                try:
                    raw.extend(os.read(master, 65536))
                except OSError:
                    return

    def plain():
        # The whole log each time: a read can end inside an escape sequence.
        text = bytes(raw).decode("utf-8", errors="replace")
        return re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07", "", text)

    attached_at = time.time()
    ended = None
    while time.time() - attached_at < 3600:
        pump(10)
        if re.search(r"(done|failed|stopped) · ", plain()):
            ended = time.time()
            break
    pump(3)
    os.write(master, b"/exit\r")
    pump(3)
    try:
        code = chat.wait(timeout=15)
    except subprocess.TimeoutExpired:
        chat.kill()
        code = "timeout"
    pump(0.5)
    attrs = termios.tcgetattr(slave)
    (out / "resume.txt").write_text(plain())
    followed = f"{ended - attached_at:.0f} s after attaching" if ended else "NOT SEEN"
    print(f"attached {attached_at - killed_at:.0f} s after the kill; the turn ended {followed}")
    print("chat exit:", code)
    lflag = attrs[3]
    print(
        "termios after exit:",
        {"ICANON": bool(lflag & termios.ICANON), "ECHO": bool(lflag & termios.ECHO), "ISIG": bool(lflag & termios.ISIG)},
    )
    print("----- the resumed chat's last 40 lines, spinner rows left out -----")
    print("\n".join([line for line in plain().splitlines() if not line.endswith(" thinking")][-40:]))
    cli_run(["--output", "json", "session", "list"])
    cli_run(["task", "list"])
    print("server calls:", run.mcp_calls(scenario, out), "starts:", run.mcp_starts(scenario, out))
    print("skills read:", run.skills_read(scenario, sorted(home.glob(".koteli/runtime/*/sessions/*.json"))))
finally:
    harnesses.stop_group(daemon)
    (home / ".koteli" / "credentials.json").unlink(missing_ok=True)
    print("daemon stopped; scratch credentials removed", flush=True)
