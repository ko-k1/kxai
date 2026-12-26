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
# The journal a scratch repo starts with: the cycle's first curation, naming no
# lesson or change IDs.
SEED_JOURNAL_ENTRY = (
    "- 2026-10-16 | curate | start the self-improvement cycle: journal, curation schedule, "
    "lesson IDs, skill pinning | used: improve-agents | helped: - | misled: - | changed: improve-agents\n"
)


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
        for relative in ("dev/now.md", "dev/tasks.md", "dev/gaps.md", "docs/quality/agent-development-flow.md"):
            (self.root / relative).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / relative, self.root / relative)
        # WHY: tests start from a loop with no lessons, proposals, or IDs in
        # its history. Copying the live loop state would make them depend on
        # what this checkout has approved so far, e.g. an approved L1 makes
        # the next proposal L2, and a skill draft waiting in the checkout
        # counts as one more proposal.
        self.clear_between("AGENTS.md", "<!-- learned:start -->\n", "<!-- learned:end -->")
        self.clear_between(".agents/pending.md", "<!-- pending:start -->\n", "<!-- pending:end -->")
        shutil.rmtree(self.root / ".agents" / "pending" / "skills", ignore_errors=True)
        self.set_journal(SEED_JOURNAL_ENTRY)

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

    def clear_between(self, relative: str, start: str, end: str) -> None:
        """Drop everything between two markers, keeping the markers."""
        text = self.read(relative)
        head, found, rest = text.partition(start)
        _, found_end, tail = rest.partition(end)
        if not found or not found_end:
            raise AssertionError(f"{relative} lost its {start.strip()} / {end.strip()} markers; update the test")
        self.write(relative, head + start + end + tail)

    def add_lessons(self, *lessons: str) -> None:
        self.edit("AGENTS.md", "<!-- learned:start -->\n", "<!-- learned:start -->\n" + "".join(f"{line}\n" for line in lessons))

    def add_proposals(self, *proposals: str) -> None:
        self.edit(".agents/pending.md", "<!-- pending:start -->\n", "<!-- pending:start -->\n" + "".join(f"{line}\n" for line in proposals))

    def set_journal(self, *entries: str) -> None:
        """Replace every journal entry, the history's and those in files, keeping the header."""
        shutil.rmtree(self.root / ".agents" / "journal", ignore_errors=True)
        header = self.read(".agents/journal.md").split("\n- ", 1)[0].rstrip("\n")
        self.write(".agents/journal.md", header + "\n\n" + "".join(entries))

    def journal_entries(self) -> list[str]:
        """The history's entries, then each entry file's, oldest first."""
        files = [self.path(".agents/journal.md"), *self.entry_files()]
        return [line for path in files for line in path.read_text(encoding="utf-8").splitlines() if line.startswith("- ")]

    def entry_files(self) -> list[Path]:
        return sorted((self.root / ".agents" / "journal").glob("*.md"))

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
