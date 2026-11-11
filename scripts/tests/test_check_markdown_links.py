"""Tests for scripts/check_markdown_links.py.

Each test writes Markdown into a scratch repository and runs the checker there.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import ROOT

GUIDE = "# Guide\n\n## Set up the daemon\n\nText.\n\n## Notes\n\nOne.\n\n## Notes\n\nTwo.\n\n## The `gate.py` steps (all of them)\n\nText.\n"


class CheckMarkdownLinksTest(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name) / "repo"
        (self.root / "scripts").mkdir(parents=True)
        shutil.copy2(ROOT / "scripts" / "check_markdown_links.py", self.root / "scripts")
        self.write("docs/guide.md", GUIDE)

    def write(self, relative: str, text: str) -> None:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def check(self) -> tuple[int, str]:
        result = subprocess.run(
            [sys.executable, "-B", "scripts/check_markdown_links.py"],
            cwd=self.root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            env={**os.environ, "PYTHONIOENCODING": "utf-8"},
            check=False,
        )
        return result.returncode, result.stdout + result.stderr

    def assert_passes(self) -> None:
        code, output = self.check()
        self.assertEqual(code, 0, output)

    def assert_fails_with(self, expected: str) -> None:
        code, output = self.check()
        self.assertEqual(code, 1, output)
        self.assertIn(expected, output)
        self.assertNotIn("Traceback", output)

    def test_accepts_links_to_files_and_their_headings(self) -> None:
        self.write(
            "README.md",
            "[a](docs/guide.md) [b](docs/guide.md#set-up-the-daemon) [c](docs/guide.md#notes-1) "
            "[d](docs/guide.md#the-gatepy-steps-all-of-them) [e](https://example.com/x#y) [f](#top)\n\n# Top\n",
        )
        self.assert_passes()

    def test_rejects_link_to_a_missing_file(self) -> None:
        self.write("README.md", "[a](docs/gone.md)\n")
        self.assert_fails_with("README.md:1: missing 'docs/gone.md'")

    def test_rejects_link_to_a_heading_that_was_renamed(self) -> None:
        self.write("README.md", "Text.\n\n[a](docs/guide.md#install-the-daemon)\n")
        self.assert_fails_with("README.md:3: no heading #install-the-daemon in 'docs/guide.md#install-the-daemon'")

    def test_rejects_link_to_a_missing_heading_of_its_own_file(self) -> None:
        self.write("README.md", "# Top\n\n[a](#bottom)\n")
        self.assert_fails_with("README.md:3: no heading #bottom in '#bottom'")

    def test_ignores_a_heading_inside_a_code_fence(self) -> None:
        self.write("docs/fenced.md", "# Fenced\n\n```markdown\n## Example heading\n```\n")
        self.write("README.md", "[a](docs/fenced.md#example-heading)\n")
        self.assert_fails_with("no heading #example-heading")

    def test_ignores_links_inside_code(self) -> None:
        self.write("README.md", "`[a](docs/gone.md#x)`\n\n```\n[b](docs/guide.md#gone)\n```\n")
        self.assert_passes()

    def test_fragment_of_a_file_that_is_not_markdown_is_not_checked(self) -> None:
        self.write("src/main.rs", "fn main() {}\n")
        self.write("README.md", "[a](src/main.rs#L1)\n")
        self.assert_passes()


if __name__ == "__main__":
    unittest.main()
