"""Drive `koteli-cli chat --provider mock` in a real pty and print its screen.

Usage: pty_chat.py <binary> <scratch-dir> [cols rows]

The child's output is replayed through a small VT model: gray (256-colour
236) background cells print as '░' when blank, so the input box is visible.
"""
import fcntl
import os
import select
import struct
import subprocess
import sys
import termios
import time
import unicodedata

binary, base = sys.argv[1], sys.argv[2]
cols = int(sys.argv[3]) if len(sys.argv) > 3 else 80
rows = int(sys.argv[4]) if len(sys.argv) > 4 else 24
home = os.path.join(base, "home")
workspace = os.path.join(home, "workspace")
os.makedirs(workspace, exist_ok=True)
env = dict(os.environ)
env["HOME"] = home
env["USERPROFILE"] = home
env.pop("RUST_LOG", None)
env["TERM"] = "xterm-256color"


def cell_width(ch):
    if unicodedata.combining(ch):
        return 0
    return 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1


class Screen:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.grid = [[(" ", None) for _ in range(cols)] for _ in range(rows)]
        self.r = self.c = 0
        self.pending = False
        self.bg = None
        self.scrolled = []

    def scroll(self):
        self.scrolled.append(self.grid.pop(0))
        self.grid.append([(" ", self.bg) for _ in range(self.cols)])

    def newline(self):
        if self.r == self.rows - 1:
            self.scroll()
        else:
            self.r += 1

    def put(self, ch):
        w = cell_width(ch)
        if w == 0:
            return
        if self.pending or self.c + w > self.cols:
            self.c = 0
            self.newline()
            self.pending = False
        self.grid[self.r][self.c] = (ch, self.bg)
        if w == 2 and self.c + 1 < self.cols:
            self.grid[self.r][self.c + 1] = ("", self.bg)
        self.c += w
        if self.c >= self.cols:
            self.c = self.cols - 1
            self.pending = True

    def sgr(self, params):
        params = params or [0]
        i = 0
        while i < len(params):
            p = params[i]
            if p == 0 or p == 49:
                self.bg = None
            elif p == 48 and i + 1 < len(params) and params[i + 1] == 5:
                self.bg = ("256", params[i + 2]); i += 2
            elif p == 48 and i + 1 < len(params) and params[i + 1] == 2:
                self.bg = ("rgb",) + tuple(params[i + 2:i + 5]); i += 4
            elif p == 38 and i + 1 < len(params) and params[i + 1] == 5:
                i += 2
            elif p == 38 and i + 1 < len(params) and params[i + 1] == 2:
                i += 4
            i += 1

    def erase(self, r, c0, c1):
        for c in range(c0, c1):
            self.grid[r][c] = (" ", self.bg)

    def csi(self, private, params, final):
        n = params[0] if params and params[0] else 1
        if final == "m" and not private:
            self.sgr(params)
        elif final == "A":
            self.r = max(0, self.r - n); self.pending = False
        elif final == "B":
            self.r = min(self.rows - 1, self.r + n); self.pending = False
        elif final == "C":
            self.c = min(self.cols - 1, self.c + n); self.pending = False
        elif final == "D":
            self.c = max(0, self.c - n); self.pending = False
        elif final == "G":
            self.c = min(self.cols - 1, n - 1); self.pending = False
        elif final == "J":
            mode = params[0] if params else 0
            if mode == 0:
                self.erase(self.r, self.c, self.cols)
                for r in range(self.r + 1, self.rows):
                    self.erase(r, 0, self.cols)
            elif mode == 2:
                for r in range(self.rows):
                    self.erase(r, 0, self.cols)
        elif final == "K":
            mode = params[0] if params else 0
            if mode == 0:
                self.erase(self.r, self.c, self.cols)
            elif mode == 2:
                self.erase(self.r, 0, self.cols)

    def feed(self, text):
        i = 0
        while i < len(text):
            ch = text[i]
            if ch == "\x1b":
                if i + 1 < len(text) and text[i + 1] == "[":
                    j = i + 2
                    private = ""
                    while j < len(text) and text[j] in "?>=":
                        private += text[j]; j += 1
                    start = j
                    while j < len(text) and not ("@" <= text[j] <= "~"):
                        j += 1
                    raw = text[start:j]
                    params = [int(p) if p.isdigit() else 0 for p in raw.split(";")] if raw else []
                    self.csi(private, params, text[j] if j < len(text) else "")
                    i = j + 1
                    continue
                if i + 1 < len(text) and text[i + 1] == "]":
                    j = text.find("\x07", i)
                    i = len(text) if j < 0 else j + 1
                    continue
                i += 2
                continue
            if ch == "\r":
                self.c = 0; self.pending = False
            elif ch == "\n":
                self.newline(); self.pending = False
            elif ch == "\b":
                self.c = max(0, self.c - 1); self.pending = False
            elif ch >= " ":
                self.put(ch)
            i += 1

    def show(self, label):
        print(f"===== {label} (cursor row {self.r}, col {self.c}) =====")
        for index, row in enumerate(self.grid):
            line = ""
            for ch, bg in row:
                if ch == "":
                    continue
                line += "░" if (ch == " " and bg == ("256", 236)) else ch
            gray = "#" if any(bg == ("256", 236) for _, bg in row) else " "
            print(f"{index:2}{gray}|{line.rstrip()}")


master, slave = os.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
child = subprocess.Popen(
    [binary, "chat", "--provider", "mock", "--root", "."],
    cwd=workspace, env=env, stdin=slave, stdout=slave, stderr=slave,
    start_new_session=True,
    preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0),
)
screen = Screen(cols, rows)
raw_log = bytearray()


def pump(seconds):
    end = time.time() + seconds
    while time.time() < end:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                data = os.read(master, 65536)
            except OSError:
                return
            raw_log.extend(data)


def snapshot(label):
    # WHY the whole log: a read can end inside an escape sequence or a
    # UTF-8 character, which a chunk-by-chunk replay would mangle.
    global screen
    screen = Screen(cols, rows)
    screen.feed(bytes(raw_log).decode("utf-8", errors="replace"))
    screen.show(label)


def send(keys, wait=0.6):
    os.write(master, keys.encode())
    pump(wait)


def lflag():
    attrs = termios.tcgetattr(slave)
    return {"ICANON": bool(attrs[3] & termios.ICANON), "ECHO": bool(attrs[3] & termios.ECHO), "ISIG": bool(attrs[3] & termios.ISIG)}


pump(4.0)
snapshot("first screen")
print("termios while the box is open:", lflag())
send("/")
snapshot("typed '/'")
send("un")
snapshot("typed '/un'")
send("\t")
snapshot("after Tab")
send("\x15")  # Ctrl+U clears
send("hello 日本語 " + "long text " * 9)
snapshot("typed a long mixed message")
send("\r", wait=3.0)
snapshot("after Enter: sent box, mock answer, new box")
for index in range(4):
    send(f"message {index}\r", wait=2.0)
snapshot("more turns: the box at the bottom of the screen")
send("x " * 50)
snapshot("a wrapping message grows the box at the bottom")
send("\x15")
send("\x1b[A")
snapshot("Up recalls the last message")
send("\x03")
snapshot("Ctrl+C cleared the text")
send("\x03", wait=2.0)
snapshot("Ctrl+C on the empty box: chat ends")
try:
    code = child.wait(timeout=10)
except subprocess.TimeoutExpired:
    child.kill()
    code = "timeout"
pump(0.3)
snapshot("after exit")
print("exit code:", code)
print("termios after exit:", lflag())
print("SGR background left set:", screen.bg)
open(os.path.join(base, "raw.bin"), "wb").write(bytes(raw_log))
tail = bytes(raw_log[-120:])
print("last bytes:", tail)
