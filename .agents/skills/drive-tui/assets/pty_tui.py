"""Drive the koteli TUI against a scratch kotelid in a real pty.

Usage: python3 -I pty_tui.py <kotelid> <koteli> <scratch-dir> [kotelid args...]

Give both binaries as absolute paths: the daemon runs in
<scratch-dir>/home/workspace. Arguments after <scratch-dir> go to kotelid,
such as a stub model's --llm-* flags.

Both processes get HOME and USERPROFILE = <scratch-dir>/home, and the TUI
starts only once the scratch daemon's endpoint record names the scratch
port. Clipboard routes are stripped from the environment, so a copy stays
an OSC 52 write into this pty. The output is replayed through a small VT
model (cursor moves, erase, SGR foreground and background):

- snapshot(label, first=14) prints rows `first` and down; a blank cell on a background
  prints as a shade per distinct background colour.
- timeline(label, keys, probes) sends keys and prints the probe cells'
  colours at every frame that changed them, in ms after the key.
- timeline_found(label, keys, colour) does the same for the cell whose
  settled background is `colour`, found after the frames arrive.

Edit the walk between `try:` and `finally:` for the change you check.
"""

import fcntl
import json
import os
import select
import signal
import socket
import struct
import subprocess
import sys
import termios
import time
import unicodedata

kotelid, koteli, base = sys.argv[1], sys.argv[2], sys.argv[3]
extra = sys.argv[4:]
cols, rows = 80, 24
home = os.path.join(base, "home")
workspace = os.path.join(home, "workspace")
os.makedirs(workspace, exist_ok=True)
env = dict(os.environ)
env["HOME"] = home
env["USERPROFILE"] = home
env.pop("RUST_LOG", None)
env.pop("KOTELI_DAEMON", None)
env["TERM"] = "xterm-256color"
for name in ("WAYLAND_DISPLAY", "DISPLAY", "TMUX", "SSH_CONNECTION", "SSH_TTY"):
    env.pop(name, None)
env["COLORTERM"] = "truecolor"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


port, http_port = free_port(), free_port()
daemon_log = open(os.path.join(base, "kotelid.log"), "wb")
daemon = subprocess.Popen(
    [kotelid, "--port", str(port), "--http-port", str(http_port), *extra],
    cwd=workspace, env=env, stdout=daemon_log, stderr=subprocess.STDOUT,
    start_new_session=True,
)
record = os.path.join(home, ".koteli", "daemon.json")
deadline = time.time() + 30
while time.time() < deadline and not os.path.exists(record):
    time.sleep(0.2)
if not os.path.exists(record) or str(port) not in open(record).read():
    daemon.send_signal(signal.SIGTERM)
    sys.exit(f"scratch daemon record missing or wrong port: {record}")
print(f"scratch daemon pid {daemon.pid} on 127.0.0.1:{port}")


def cell_width(ch):
    if unicodedata.combining(ch):
        return 0
    return 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1


class Screen:
    def __init__(self):
        self.grid = [[(" ", None, None) for _ in range(cols)] for _ in range(rows)]
        self.r = self.c = 0
        self.bg = None
        self.fg = None
        self.pending = False

    def put(self, ch):
        w = cell_width(ch)
        if w == 0:
            return
        if self.pending or self.c + w > cols:
            self.c = 0
            self.r = min(rows - 1, self.r + 1)
            self.pending = False
        self.grid[self.r][self.c] = (ch, self.fg, self.bg)
        if w == 2 and self.c + 1 < cols:
            self.grid[self.r][self.c + 1] = ("", self.fg, self.bg)
        self.c += w
        if self.c >= cols:
            self.c = cols - 1
            self.pending = True

    def sgr(self, params):
        params = params or [0]
        i = 0
        while i < len(params):
            p = params[i]
            if p == 0:
                self.bg = None
                self.fg = None
            elif p == 49:
                self.bg = None
            elif p == 39:
                self.fg = None
            elif p == 48 and i + 1 < len(params) and params[i + 1] == 5:
                self.bg = ("256", params[i + 2]); i += 2
            elif p == 48 and i + 1 < len(params) and params[i + 1] == 2:
                self.bg = tuple(params[i + 2:i + 5]); i += 4
            elif 40 <= p <= 47 or 100 <= p <= 107:
                self.bg = ("ansi", p)
            elif p == 38 and i + 1 < len(params) and params[i + 1] == 5:
                self.fg = ("256", params[i + 2]); i += 2
            elif p == 38 and i + 1 < len(params) and params[i + 1] == 2:
                self.fg = tuple(params[i + 2:i + 5]); i += 4
            i += 1

    def erase(self, r, c0, c1):
        for c in range(c0, c1):
            self.grid[r][c] = (" ", None, self.bg)

    def csi(self, private, params, final):
        n = params[0] if params and params[0] else 1
        if private:
            if final in "hl" and 1049 in params:
                self.erase_all()
            return
        if final == "m":
            self.sgr(params)
        elif final in "Hf":
            r = params[0] if len(params) > 0 and params[0] else 1
            c = params[1] if len(params) > 1 and params[1] else 1
            self.r, self.c = min(rows, r) - 1, min(cols, c) - 1
            self.pending = False
        elif final == "A":
            self.r = max(0, self.r - n); self.pending = False
        elif final == "B":
            self.r = min(rows - 1, self.r + n); self.pending = False
        elif final == "C":
            self.c = min(cols - 1, self.c + n); self.pending = False
        elif final == "D":
            self.c = max(0, self.c - n); self.pending = False
        elif final == "G":
            self.c = min(cols - 1, n - 1); self.pending = False
        elif final == "J":
            mode = params[0] if params else 0
            if mode == 2:
                self.erase_all()
            elif mode == 0:
                self.erase(self.r, self.c, cols)
                for r in range(self.r + 1, rows):
                    self.erase(r, 0, cols)
        elif final == "K":
            mode = params[0] if params else 0
            if mode == 0:
                self.erase(self.r, self.c, cols)
            elif mode == 2:
                self.erase(self.r, 0, cols)

    def erase_all(self):
        for r in range(rows):
            self.erase(r, 0, cols)

    def feed(self, text):
        i = 0
        while i < len(text):
            ch = text[i]
            if ch == "\x1b":
                if i + 1 < len(text) and text[i + 1] == "[":
                    j = i + 2
                    private = ""
                    while j < len(text) and text[j] in "?>=<":
                        private += text[j]; j += 1
                    start = j
                    while j < len(text) and not ("@" <= text[j] <= "~"):
                        j += 1
                    raw = text[start:j].replace(":", ";")
                    params = [int(p) if p.isdigit() else 0 for p in raw.split(";")] if raw else []
                    self.csi(private, params, text[j] if j < len(text) else "")
                    i = j + 1
                    continue
                if i + 1 < len(text) and text[i + 1] in "]P_":
                    bel = text.find("\x07", i)
                    st = text.find("\x1b\\", i)
                    ends = [e for e in (bel, st) if e >= 0]
                    end = min(ends) if ends else len(text)
                    i = end + (2 if end == st else 1)
                    continue
                i += 2
                continue
            if ch == "\r":
                self.c = 0; self.pending = False
            elif ch == "\n":
                self.r = min(rows - 1, self.r + 1); self.pending = False
            elif ch >= " ":
                self.put(ch)
            i += 1

    def show(self, label, first=14):
        shades = {}
        print(f"===== {label} =====")
        for index in range(first, rows):
            line = ""
            for ch, _fg, bg in self.grid[index]:
                if ch == "":
                    continue
                if ch == " " and bg is not None:
                    shades.setdefault(bg, "░▒▓"[min(len(shades), 2)])
                    line += shades[bg]
                else:
                    line += ch
            print(f"{index:2}|{line}|")
        print("   backgrounds:", {shade: bg for bg, shade in shades.items()})


master, slave = os.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
tui = subprocess.Popen(
    [koteli], cwd=workspace, env=env, stdin=slave, stdout=slave, stderr=slave,
    start_new_session=True,
    preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0),
)
raw_log = bytearray()
chunks = []  # (time, end offset in raw_log)


def pump(seconds):
    end = time.time() + seconds
    while time.time() < end:
        ready, _, _ = select.select([master], [], [], 0.005)
        if ready:
            try:
                raw_log.extend(os.read(master, 65536))
            except OSError:
                return
            chunks.append((time.time(), len(raw_log)))


def screen_at(offset):
    screen = Screen()
    screen.feed(bytes(raw_log[:offset]).decode("utf-8", errors="replace"))
    return screen


def snapshot(label, first=14):
    screen_at(len(raw_log)).show(label, first)


def send(keys, wait=0.8):
    os.write(master, keys.encode())
    pump(wait)


def timeline(label, keys, probes, wait=1.0):
    """Send `keys`, then print each probe cell's colours at every frame
    that changed them, with milliseconds since the key."""
    start = time.time()
    first = len(chunks)
    send(keys, wait)
    print(f"===== {label}: colours per frame, ms after the key =====")
    last = None
    for at, offset in chunks[first:]:
        screen = screen_at(offset)
        values = []
        for name, (r, c, which) in probes.items():
            ch, fg, bg = screen.grid[r][c]
            values.append(f"{name}={ch!r}:{fg if which == 'fg' else bg}")
        if values != last:
            print(f"  +{(at - start) * 1000:5.0f} ms  " + "  ".join(values))
            last = values


def find_cell(needle, below=20):
    screen = screen_at(len(raw_log))
    for r in range(min(below, rows)):
        text = "".join(ch or "" for ch, _, _ in screen.grid[r])
        at = text.find(needle)
        if at >= 0:
            return r, at
    return None


def timeline_found(label, keys, colour, wait=1.0):
    """Send `keys`, find the cell whose settled background is `colour`,
    and print its background at every frame since the key."""
    start = time.time()
    first = len(chunks)
    send(keys, wait)
    final = screen_at(len(raw_log))
    cell = next(((r, c) for r in range(20) for c in range(cols) if final.grid[r][c][2] == colour), None)
    print(f"===== {label}: cell {cell}, background per frame, ms after the key =====")
    if cell is None:
        return
    r, c = cell
    print("   row:", "".join(ch or "" for ch, _, _ in final.grid[r]).rstrip())
    last = None
    for at, offset in chunks[first:]:
        value = screen_at(offset).grid[r][c]
        if value != last:
            print(f"  +{(at - start) * 1000:5.0f} ms  {value[0]!r} bg={value[2]}")
            last = value


try:
    pump(5.0)
    send("hello there", 0.5)
    send("\r", 4.0)
    snapshot("after a mock turn: the composer")
    timeline("Ctrl+O: the Transcript bar opens", "\x0f", {
        "key j": (21, 2, "fg"), "name T": (22, 2, "fg")})
    snapshot("Ctrl+O settled")
finally:
    tui.send_signal(signal.SIGTERM)
    try:
        tui.wait(timeout=5)
    except subprocess.TimeoutExpired:
        tui.kill()
    daemon.send_signal(signal.SIGTERM)
    try:
        print("daemon exit:", daemon.wait(timeout=15))
    except subprocess.TimeoutExpired:
        daemon.kill()
        print("daemon killed")
    print("record left:", os.path.exists(record))
    open(os.path.join(base, "raw.bin"), "wb").write(bytes(raw_log))
