"""A scratch copy of the agent instruction files, for tests that plant problems."""

from __future__ import annotations

import datetime as dt
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LOOP = ".agents/skills/improve-agents/scripts/loop.py"
TODAY = dt.datetime.now().astimezone().date()


class ScratchRepo:
    """Everything check_agent_files.py and loop.py read, copied under `base/repo`."""

    def __init__(self, base: Path) -> None:
        self.base = base
        self.root = base / "repo"
        (self.root / "scripts").mkdir(parents=True)
        shutil.copy2(ROOT / "scripts" / "check_agent_files.py", self.root / "scripts")
        (self.root / ".github" / "workflows").mkdir(parents=True)
        shutil.copy2(ROOT / ".github" / "workflows" / "rust.yml", self.root / ".github" / "workflows")
        shutil.copy2(ROOT / "AGENTS.md", self.root / "AGENTS.md")
        shutil.copytree(ROOT / ".agents", self.root / ".agents", ignore=shutil.ignore_patterns("__pycache__"))

    def path(self, relative: str) -> Path:
        return self.root / relative

    def read(self, relative: str) -> str:
        return self.path(relative).read_text(encoding="utf-8")

    def write(self, relative: str, text: str) -> None:
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def edit(self, relative: str, old: str, new: str) -> None:
        text = self.read(relative)
        if old not in text:
            raise AssertionError(f"{relative} no longer contains {old!r}; update the test")
        self.write(relative, text.replace(old, new, 1))

    def add_lessons(self, *lessons: str) -> None:
        self.edit("AGENTS.md", "<!-- learned:start -->\n", "<!-- learned:start -->\n" + "".join(f"{line}\n" for line in lessons))

    def add_proposals(self, *proposals: str) -> None:
        self.edit(".agents/pending.md", "<!-- pending:start -->\n", "<!-- pending:start -->\n" + "".join(f"{line}\n" for line in proposals))

    def set_journal(self, *entries: str) -> None:
        """Replace every journal entry, keeping the header."""
        header = self.read(".agents/journal.md").split("\n- ", 1)[0].rstrip("\n")
        self.write(".agents/journal.md", header + "\n\n" + "".join(entries))

    def journal_entries(self) -> list[str]:
        return [line for line in self.read(".agents/journal.md").splitlines() if line.startswith("- ")]

    def run(self, *args: str) -> tuple[int, str]:
        result = subprocess.run(
            [sys.executable, "-B", *args],
            cwd=self.root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            env={**os.environ, "PYTHONIOENCODING": "utf-8"},
            check=False,
        )
        return result.returncode, result.stdout + result.stderr

    def check(self) -> tuple[int, str]:
        return self.run("scripts/check_agent_files.py")

    def loop(self, *args: str) -> tuple[int, str]:
        return self.run(LOOP, *args)


def entry(days_ago: int, kind: str, outcome: str, used: str = "-", helped: str = "-", misled: str = "-", changed: str = "-") -> str:
    date = (TODAY - dt.timedelta(days=days_ago)).isoformat()
    return f"- {date} | {kind} | {outcome} | used: {used} | helped: {helped} | misled: {misled} | changed: {changed}\n"
