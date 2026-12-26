"""Stop a followed turn and an own turn from `koteli-cli chat --resume`.

Usage: python3 -I resume_stop.py <bin dir> <out dir> <stub port>

A scratch HOME and project, `kotelid` on two free ports with the stub model
as its default, `ask --yes "SLOW please"` in the background, then
`chat --resume <id> --yes` in a pty: Ctrl+C stops the followed turn, then
the chat sends `RUNSLOW please`, Ctrl+C stops it after its bash call, `go
on` is answered, and Ctrl+C at the prompt ends the chat.
"""
import fcntl, json, os, re, select, signal, socket, struct, subprocess, sys, termios, time
from pathlib import Path

bins, out, stub_port = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3]
cli, daemon_bin = bins / "koteli-cli", bins / "kotelid"
out.mkdir(parents=True, exist_ok=False)
home, project = out / "home", out / "project"
project.mkdir(parents=True)
env = dict(os.environ)
env.update(HOME=str(home), USERPROFILE=str(home), TERM="xterm-256color")
env.pop("RUST_LOG", None)
stub = f"http://127.0.0.1:{stub_port}"


def free_ports(n):
    socks = [socket.socket() for _ in range(n)]
    for s in socks:
        s.bind(("127.0.0.1", 0))
    ports = [s.getsockname()[1] for s in socks]
    for s in socks:
        s.close()
    return ports


port, http_port = free_ports(2)


def records():
    root = home / ".koteli"
    return list(root.rglob("daemon.json")) if root.exists() else []


def start_daemon(log_name):
    for record in records():
        record.unlink()
    daemon = subprocess.Popen(
        [str(daemon_bin), "--port", str(port), "--http-port", str(http_port),
         "--llm-provider", "stub", "--llm-base-url", stub, "--llm-model", "stub",
         "--llm-api-key", "stub-key"],
        cwd=project, env=env, stdin=subprocess.DEVNULL,
        stdout=(out / log_name).open("w"), stderr=subprocess.STDOUT, start_new_session=True)
    # WHY the record first: until it names this port, discovery would reach
    # a daemon of the user's on the default port.
    deadline = time.time() + 60
    while not any(re.search(rf'"port":\s*{port}\b', r.read_text()) for r in records()):
        if daemon.poll() is not None or time.time() > deadline:
            raise SystemExit(f"the scratch daemon wrote no record: {(out / log_name).read_text()[-2000:]}")
        time.sleep(0.3)
    return daemon


def stop_daemon(daemon):
    daemon.terminate()
    try:
        daemon.wait(timeout=20)
    except subprocess.TimeoutExpired:
        daemon.kill()
        daemon.wait()


def cli_run(*command):
    done = subprocess.run([str(cli), *command], cwd=project, env=env, capture_output=True,
                          text=True, timeout=60, stdin=subprocess.DEVNULL)
    print(f"$ koteli-cli {' '.join(command)}  -> exit {done.returncode}\n{done.stdout}{done.stderr}", flush=True)
    return done


daemon = start_daemon("kotelid-seed.log")
stop_daemon(daemon)
agents = home / ".koteli" / "agents.toml"
print("seeded agents.toml:\n" + (agents.read_text() if agents.exists() else "(none)"), flush=True)
daemon = start_daemon("kotelid.log")
chat = ask = None
try:
    cli_run("status")
    ask = subprocess.Popen([str(cli), "ask", "--yes", "--timeout", "600", "SLOW please"],
                           cwd=project, env=env, stdin=subprocess.DEVNULL,
                           stdout=(out / "ask.out").open("w"), stderr=(out / "ask.err").open("w"),
                           start_new_session=True)
    time.sleep(4)
    listed = cli_run("--output", "json", "session", "list")
    sessions = [json.loads(line) for line in listed.stdout.splitlines() if line.strip()]
    session = sessions[0]["session_id"]

    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    chat = subprocess.Popen([str(cli), "chat", "--resume", session, "--yes"], cwd=project, env=env,
                            stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
                            preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
    log = bytearray()

    def pump(seconds):
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([master], [], [], 0.05)
            if ready:
                try:
                    log.extend(os.read(master, 65536))
                except OSError:
                    return

    def show(label):
        text = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", log.decode("utf-8", "replace"))
        rows = [row.rstrip() for row in text.replace("\r\n", "\n").replace("\r", "\n").split("\n")]
        print(f"===== {label} =====")
        for row in [row for row in rows if row.strip()][-14:]:
            print("  |" + row)

    def send(keys, wait):
        os.write(master, keys.encode())
        pump(wait)

    pump(4)
    show("following the turn ask started")
    send("\x03", 5)
    show("Ctrl+C: the followed turn stopped, the chat goes on")
    print("ask exit after the stop:", ask.poll(), "| ask stderr:", (out / "ask.err").read_text().strip()[-300:])
    send("RUNSLOW please\r", 6)
    show("its own turn: bash ran under --yes, the answer streams")
    send("\x03", 5)
    show("Ctrl+C after bash completed")
    send("go on\r", 4)
    show("go on")
    send("\x03", 3)
    try:
        code = chat.wait(timeout=10)
    except subprocess.TimeoutExpired:
        code = "timeout"
    pump(0.3)
    show("Ctrl+C at the prompt")
    attrs = termios.tcgetattr(slave)
    print("chat exit code:", code)
    print("termios after exit:", {"ICANON": bool(attrs[3] & termios.ICANON), "ECHO": bool(attrs[3] & termios.ECHO), "ISIG": bool(attrs[3] & termios.ISIG)})
    cli_run("--output", "json", "session", "list")
finally:
    for proc in (chat, ask):
        if proc is not None and proc.poll() is None:
            os.killpg(proc.pid, signal.SIGKILL)
    stop_daemon(daemon)
    print("daemon stopped:", daemon.returncode)
