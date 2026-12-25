#!/usr/bin/env python3
"""Start each program of a release build and check that it runs.

Usage: check_release_binaries.py <directory holding koteli-cli, kotelid, and koteli>

`koteli-cli` and `kotelid` print the workspace's version. `koteli`, the TUI,
has no such option and needs a terminal, so it is started on one of its own and
must take over the screen. Each runs in a scratch home. Unix only.
"""

import os
import pty
import re
import select
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ALTERNATE_SCREEN = b"\x1b[?1049h"
DEADLINE_SECS = 30


def workspace_version(root):
    manifest = (root / "Cargo.toml").read_text(encoding="utf-8")
    package = manifest.split("[workspace.package]", 1)[1]
    return re.search(r'^version = "([^"]+)"', package, re.MULTILINE).group(1)


def prints_version(program, version, home):
    """What is wrong with `program --version`, or None."""
    try:
        run = subprocess.run(
            [program, "--version"],
            env={**os.environ, "HOME": home},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=DEADLINE_SECS,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        return str(error)
    if run.returncode != 0 or run.stdout.strip() != f"{program.name} {version}":
        return f"exit {run.returncode}, printed {run.stdout + run.stderr!r}"
    return None


def takes_the_screen(program, home):
    """What is wrong with `program` started on a terminal, or None."""
    screen, terminal = pty.openpty()
    try:
        # WHY a remote no one named: the TUI then connects to no daemon, where
        # it would find one that runs on this machine.
        child = subprocess.Popen(
            [program, "--daemon", "release-check"],
            env={**os.environ, "HOME": home, "TERM": "xterm-256color"},
            stdin=terminal,
            stdout=terminal,
            stderr=terminal,
            start_new_session=True,
        )
    except OSError as error:
        os.close(screen)
        return str(error)
    finally:
        os.close(terminal)
    drawn = b""
    deadline = time.monotonic() + DEADLINE_SECS
    try:
        while ALTERNATE_SCREEN not in drawn and time.monotonic() < deadline:
            if select.select([screen], [], [], 0.2)[0]:
                read = os.read(screen, 65536)
                if not read:
                    break  # macOS ends a terminal no program holds so.
                drawn += read
            elif child.poll() is not None:
                break
    except OSError:
        pass  # Linux ends it with an error.
    finally:
        child.kill()
        child.wait()
        os.close(screen)
    return None if ALTERNATE_SCREEN in drawn else f"drew no screen: {drawn[-400:]!r}"


def check(directory, version):
    """The problems of the programs in `directory`, one line each."""
    problems = []
    with tempfile.TemporaryDirectory() as home:
        for name in ("koteli-cli", "kotelid", "koteli"):
            program = directory / name
            if name == "koteli":
                problem = takes_the_screen(program, home)
            else:
                problem = prints_version(program, version, home)
            print(f"{name}: {problem or 'starts'}")
            if problem:
                problems.append(f"{name}: {problem}")
    return problems


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    version = workspace_version(Path(__file__).resolve().parent.parent)
    sys.exit(1 if check(Path(sys.argv[1]).resolve(), version) else 0)


if __name__ == "__main__":
    main()
